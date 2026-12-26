use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::{
    Config, StowError,
    conflict::{ConflictKind, ConflictSet},
    ignore::Patterns,
    symlink::{create_symlink, is_stow_symlink, is_symlink, read_link_target, remove_symlink},
};

/// Appended to a package file's name for the copy made when adopting a file
/// from another filesystem.
const ADOPT_COPY_SUFFIX: &str = ".bestow-adopt";

/// A planned filesystem action collected before any changes are made.
#[derive(Debug)]
pub enum Action {
    CreateSymlink {
        src: PathBuf,
        dst: PathBuf,
    },
    CreateDir {
        path: PathBuf,
    },
    RemoveSymlink {
        path: PathBuf,
    },
    /// Remove a directory that earlier actions left empty.
    RemoveDir {
        path: PathBuf,
    },
    /// Move the target's file over the package's file.
    Adopt {
        target: PathBuf,
        package_file: PathBuf,
    },
    /// Unfold a folded directory symlink into a real dir with per-file symlinks,
    /// except to ignored files.
    Unfold {
        dir: PathBuf,
        existing_link_target: PathBuf,
    },
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Action::CreateSymlink { src, dst } => {
                write!(f, "symlink {} -> {}", dst.display(), src.display())
            }
            Action::CreateDir { path } => write!(f, "mkdir {}", path.display()),
            Action::RemoveSymlink { path } => write!(f, "remove symlink {}", path.display()),
            Action::RemoveDir { path } => write!(f, "rmdir {}", path.display()),
            Action::Adopt {
                target,
                package_file,
            } => write!(
                f,
                "adopt {} into {}",
                target.display(),
                package_file.display()
            ),
            Action::Unfold {
                dir,
                existing_link_target,
            } => write!(
                f,
                "unfold {} (was -> {})",
                dir.display(),
                existing_link_target.display()
            ),
        }
    }
}

/// Compute a relative path from `from` (a file path) to `to`.
/// Both paths must be absolute.
fn relative_path(from: &Path, to: &Path) -> PathBuf {
    // from is the symlink location; we need the path relative to its parent dir.
    let from_dir = from.parent().unwrap_or(Path::new("/"));
    let mut from_components: Vec<_> = from_dir.components().collect();
    let mut to_components: Vec<_> = to.components().collect();

    // Strip common prefix
    let common_len = from_components
        .iter()
        .zip(to_components.iter())
        .take_while(|(a, b)| a == b)
        .count();
    from_components.drain(..common_len);
    to_components.drain(..common_len);

    let mut rel = PathBuf::new();
    for _ in &from_components {
        rel.push("..");
    }
    for c in &to_components {
        rel.push(c);
    }
    if rel.as_os_str().is_empty() {
        rel.push(".");
    }
    rel
}

/// Planned actions, and what they will change in the target.
///
/// Packages stowed by the same plan are planned as if the actions before them had
/// already run. Unstowing has to be planned first.
#[derive(Debug, Default)]
pub struct StowPlan {
    pub actions: Vec<Action>,
    /// Links that will be made, with the path each resolves to.
    links: HashMap<PathBuf, PathBuf>,
    /// Folded directories that will be unfolded, with the directory whose
    /// entries each will hold links to. On disk, paths in them still lead into
    /// that directory, so they must not be looked up there.
    unfolded: HashMap<PathBuf, PathBuf>,
    /// Links and directories that unstowing will remove.
    removed: HashSet<PathBuf>,
}

impl StowPlan {
    /// What will be at `path` in the target once the planned actions have run.
    fn existing_at(&self, path: &Path) -> Result<Existing, StowError> {
        // A planned link to a directory may itself be unfolded later on.
        if self.unfolded.contains_key(path) {
            return Ok(Existing::Dir);
        }
        if let Some(owner) = self.links.get(path) {
            return Ok(Existing::Link(owner.clone()));
        }
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
            && let Some(dir) = self.unfolded.get(parent)
        {
            return Ok(Existing::after_unfold(dir.join(name)));
        }
        // Checked last, as a removed directory may have been linked and unfolded
        // again since.
        if self.removed.contains(path) {
            return Ok(Existing::Nothing);
        }
        Existing::at(path)
    }

    /// Plan a link at `dst` to the absolute path `src`.
    fn link(&mut self, src: PathBuf, dst: PathBuf) {
        self.actions.push(Action::CreateSymlink {
            src: relative_path(&dst, &src),
            dst: dst.clone(),
        });
        self.links.insert(dst, src);
    }

    /// Plan replacing another package's link at `dst` with one to `src`.
    fn replace_link(&mut self, src: PathBuf, dst: PathBuf) {
        self.actions
            .push(Action::RemoveSymlink { path: dst.clone() });
        self.link(src, dst);
    }

    /// Plan unfolding `dir`, a link to the directory `owner`.
    fn unfold(&mut self, dir: PathBuf, owner: PathBuf) {
        self.actions.push(Action::Unfold {
            existing_link_target: relative_path(&dir, &owner),
            dir: dir.clone(),
        });
        self.unfolded.insert(dir, owner);
    }

    /// Plan removing a package's link at `path`.
    fn unlink(&mut self, path: PathBuf) {
        // Several packages, or one named twice, may lead to the same link.
        if self.removed.insert(path.clone()) {
            self.actions.push(Action::RemoveSymlink { path });
        }
    }

    /// Plan removing the directories under `target_dir` that will be empty once
    /// the planned links are gone. Never removes `target_dir` itself.
    fn remove_emptied_dirs(&mut self, target_dir: &Path) {
        let links: Vec<_> = self
            .actions
            .iter()
            .filter_map(|action| match action {
                Action::RemoveSymlink { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        for link in &links {
            let parents = link
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(target_dir) && *dir != target_dir);

            for dir in parents {
                if self.removed.contains(dir) || !self.will_be_empty(dir) {
                    break;
                }
                self.removed.insert(dir.to_path_buf());
                self.actions.push(Action::RemoveDir {
                    path: dir.to_path_buf(),
                });
            }
        }
    }

    /// Whether the planned removals leave nothing in `dir`. A directory that we
    /// may not list is not known to be empty.
    fn will_be_empty(&self, dir: &Path) -> bool {
        std::fs::read_dir(dir).is_ok_and(|mut entries| {
            entries.all(|entry| entry.is_ok_and(|e| self.removed.contains(&e.path())))
        })
    }
}

/// Add the actions for stowing a single package to `plan`.
pub fn plan_stow(
    package: &str,
    config: &Config,
    patterns: &Patterns,
    conflicts: &mut ConflictSet,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let package_dir = config.stow_dir.join(package);
    if !package_dir.is_dir() {
        return Err(StowError::PackageNotFound(package.to_string()));
    }
    // Canonicalize so relative symlink targets are computed correctly on
    // platforms where temp/home dirs involve symlinks (e.g. /var → /private/var on macOS).
    let package_dir = std::fs::canonicalize(&package_dir).unwrap_or(package_dir);
    let target_dir = std::fs::canonicalize(&config.target_dir).unwrap_or(config.target_dir.clone());

    plan_stow_dir(
        &package_dir,
        &target_dir,
        false,
        config,
        patterns,
        conflicts,
        plan,
    )
}

/// What is at a path in the target when the planned actions reach it.
enum Existing {
    Nothing,
    /// A symlink, with the path it resolves to.
    Link(PathBuf),
    Dir,
    File,
}

impl Existing {
    fn at(path: &Path) -> Result<Self, StowError> {
        if is_symlink(path) {
            let link_target = read_link_target(path)?;
            // Joining an absolute link target replaces the parent.
            let resolved = path.parent().unwrap_or(Path::new(".")).join(link_target);
            Ok(Self::Link(
                std::fs::canonicalize(&resolved).unwrap_or(resolved),
            ))
        } else if path.is_dir() {
            Ok(Self::Dir)
        } else if path.exists() {
            Ok(Self::File)
        } else {
            Ok(Self::Nothing)
        }
    }

    /// The link that `Action::Unfold` will make for `path`, an entry of the
    /// directory that the folded link points to.
    fn after_unfold(path: PathBuf) -> Self {
        if path.symlink_metadata().is_ok() {
            Self::Link(std::fs::canonicalize(&path).unwrap_or(path))
        } else {
            Self::Nothing
        }
    }
}

/// Plan stowing the entries of `src_dir` into `dst_dir`.
///
/// `unfolding` is set if stowing this package is what unfolds `dst_dir`, so
/// that every link in there is made for the package that owned the directory.
fn plan_stow_dir(
    src_dir: &Path,
    dst_dir: &Path,
    unfolding: bool,
    config: &Config,
    patterns: &Patterns,
    conflicts: &mut ConflictSet,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let entries = std::fs::read_dir(src_dir).map_err(|e| StowError::Io {
        path: src_dir.to_path_buf(),
        source: e,
    })?;

    // The target may contain the stow directory. Replacing anything in there
    // would change a package.
    let in_stow_dir =
        !plan.unfolded.contains_key(dst_dir) && is_in_stow_dir(dst_dir, &config.stow_dir);

    for entry in entries {
        let entry = entry.map_err(|e| StowError::Io {
            path: src_dir.to_path_buf(),
            source: e,
        })?;
        let src_path = entry.path();

        if patterns.should_ignore(&src_path) {
            continue;
        }

        let dst_path = dst_dir.join(entry.file_name());
        let existing = plan.existing_at(&dst_path)?;

        let src_abs = std::fs::canonicalize(&src_path).unwrap_or_else(|_| src_path.clone());
        let src_is_dir = src_path.is_dir() && !is_symlink(&src_path);

        match existing {
            // A directory is folded: a single link represents the entire subtree.
            Existing::Nothing => plan.link(src_abs, dst_path),
            Existing::Link(owner) if is_in_stow_dir(&owner, &config.stow_dir) => {
                if owner == src_abs {
                    // Already stowed
                } else if src_is_dir && owner.is_dir() {
                    // A different package owns this directory -- unfold and merge.
                    // With nothing to merge, unfolding could leave an empty
                    // directory that no package's links lead unstowing to.
                    if has_entries_to_stow(&src_path, patterns)? {
                        plan.unfold(dst_path.clone(), owner);
                        plan_stow_dir(
                            &src_path, &dst_path, true, config, patterns, conflicts, plan,
                        )?;
                    }
                } else if patterns.should_defer(&dst_path) {
                    // defer: skip
                } else if !src_is_dir && !in_stow_dir && patterns.should_override(&dst_path) {
                    plan.replace_link(src_abs, dst_path);
                } else {
                    conflicts.add(dst_path, ConflictKind::OwnedByOther { owner });
                }
            }
            Existing::Dir if src_is_dir => plan_stow_dir(
                &src_path, &dst_path, false, config, patterns, conflicts, plan,
            )?,
            _ if patterns.should_defer(&dst_path) => {}
            Existing::File
                if !src_is_dir
                    && config.adopt
                    && dst_path.is_file()
                    && !is_in_stow_dir(&dst_path, &config.stow_dir) =>
            {
                // The move replaces `src_path` itself, even if it is a symlink,
                // so link to it rather than to what it resolves to now.
                plan.actions.push(Action::Adopt {
                    target: dst_path.clone(),
                    package_file: src_path.clone(),
                });
                plan.link(src_path, dst_path);
            }
            // Unfolding makes this link for the other package, wherever it leads.
            Existing::Link(_)
                if !src_is_dir && unfolding && patterns.should_override(&dst_path) =>
            {
                plan.replace_link(src_abs, dst_path);
            }
            _ => conflicts.add(dst_path, ConflictKind::ExistingFile),
        }
    }
    Ok(())
}

/// Returns true if `dir` in a package has any entry that is not ignored.
fn has_entries_to_stow(dir: &Path, patterns: &Patterns) -> Result<bool, StowError> {
    let io_error = |source| StowError::Io {
        path: dir.to_path_buf(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(io_error)? {
        if !patterns.should_ignore(&entry.map_err(io_error)?.path()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Returns true if `path` resolves to somewhere inside `stow_dir`, as it does
/// when one of its parents is a folded directory. Such a file belongs to a package.
fn is_in_stow_dir(path: &Path, stow_dir: &Path) -> bool {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let stow_dir = std::fs::canonicalize(stow_dir).unwrap_or_else(|_| stow_dir.to_path_buf());
    path.starts_with(stow_dir)
}

/// Add the actions for unstowing `packages` to `plan`, including the removal of
/// the directories that this leaves empty.
pub fn plan_unstow(
    packages: &[String],
    config: &Config,
    patterns: &Patterns,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let target_dir = std::fs::canonicalize(&config.target_dir).unwrap_or(config.target_dir.clone());
    for package in packages {
        let package_dir = config.stow_dir.join(package);
        if !package_dir.is_dir() {
            return Err(StowError::PackageNotFound(package.to_string()));
        }
        // Canonicalize so symlink resolution works correctly on platforms where
        // temp/home dirs involve symlinks (e.g. /var → /private/var on macOS).
        let package_dir = std::fs::canonicalize(&package_dir).unwrap_or(package_dir);
        plan_unstow_dir(&package_dir, &target_dir, config, patterns, plan)?;
    }
    plan.remove_emptied_dirs(&target_dir);
    Ok(())
}

fn plan_unstow_dir(
    src_dir: &Path,
    dst_dir: &Path,
    config: &Config,
    patterns: &Patterns,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let Ok(read) = std::fs::read_dir(src_dir) else {
        return Ok(());
    };

    for entry in read {
        let entry = entry.map_err(|e| StowError::Io {
            path: src_dir.to_path_buf(),
            source: e,
        })?;
        let src_path = entry.path();
        if patterns.should_ignore(&src_path) {
            continue;
        }
        let dst_path = dst_dir.join(entry.file_name());

        if src_path.is_dir() && !is_symlink(&src_path) {
            // Recurse into real dirs
            if is_symlink(&dst_path) && is_stow_symlink(&dst_path, &config.stow_dir) {
                // Folded dir symlink pointing to our package — remove it
                if let Ok(tgt) = read_link_target(&dst_path) {
                    let abs_tgt = if tgt.is_absolute() {
                        tgt
                    } else {
                        dst_path.parent().unwrap_or(Path::new(".")).join(tgt)
                    };
                    let pkg_abs =
                        std::fs::canonicalize(&src_path).unwrap_or_else(|_| src_path.clone());
                    let abs_tgt = std::fs::canonicalize(&abs_tgt).unwrap_or(abs_tgt);
                    if pkg_abs == abs_tgt {
                        plan.unlink(dst_path);
                    }
                }
            } else if dst_path.is_dir() && !is_symlink(&dst_path) {
                plan_unstow_dir(&src_path, &dst_path, config, patterns, plan)?;
            }
        } else if is_symlink(&dst_path) && is_stow_symlink(&dst_path, &config.stow_dir) {
            // Check it points to this package's file
            if let Ok(tgt) = read_link_target(&dst_path) {
                let abs_tgt = if tgt.is_absolute() {
                    tgt
                } else {
                    dst_path.parent().unwrap_or(Path::new(".")).join(tgt)
                };
                let src_abs = std::fs::canonicalize(&src_path).unwrap_or_else(|_| src_path.clone());
                let abs_tgt = std::fs::canonicalize(&abs_tgt).unwrap_or(abs_tgt);
                if src_abs == abs_tgt {
                    plan.unlink(dst_path);
                }
            }
        }
    }
    Ok(())
}

/// Execute a list of planned actions.
pub fn execute_actions(
    actions: &[Action],
    config: &Config,
    patterns: &Patterns,
) -> Result<(), StowError> {
    for action in actions {
        if config.verbose >= 1 {
            eprintln!("[bestow] {action}");
        }
        match action {
            Action::CreateSymlink { src, dst } => {
                if let Some(parent) = dst.parent()
                    && !parent.exists()
                {
                    std::fs::create_dir_all(parent).map_err(|e| StowError::Io {
                        path: parent.to_path_buf(),
                        source: e,
                    })?;
                }
                create_symlink(src, dst)?;
            }
            Action::CreateDir { path } => {
                std::fs::create_dir_all(path).map_err(|e| StowError::Io {
                    path: path.clone(),
                    source: e,
                })?;
            }
            Action::RemoveSymlink { path } => {
                if is_symlink(path) {
                    remove_symlink(path)?;
                }
            }
            Action::RemoveDir { path } => {
                std::fs::remove_dir(path).map_err(|e| StowError::Io {
                    path: path.clone(),
                    source: e,
                })?;
            }
            Action::Adopt {
                target,
                package_file,
            } => move_file(target, package_file)?,
            Action::Unfold {
                dir,
                existing_link_target,
            } => {
                // Resolve the existing target dir
                let abs_target = if existing_link_target.is_absolute() {
                    existing_link_target.clone()
                } else {
                    dir.parent()
                        .unwrap_or(Path::new("."))
                        .join(existing_link_target)
                };

                // Remove the folded symlink
                remove_symlink(dir)?;

                // Create a real directory
                std::fs::create_dir(dir).map_err(|e| StowError::Io {
                    path: dir.clone(),
                    source: e,
                })?;

                // Re-create individual symlinks for what stowing the old target
                // into a real directory would have linked. Unstowing skips ignored
                // files, so links to them would be left behind.
                if abs_target.is_dir() {
                    for entry in std::fs::read_dir(&abs_target).map_err(|e| StowError::Io {
                        path: abs_target.clone(),
                        source: e,
                    })? {
                        let entry = entry.map_err(|e| StowError::Io {
                            path: abs_target.clone(),
                            source: e,
                        })?;
                        let inner_src = entry.path();
                        if patterns.should_ignore(&inner_src) {
                            continue;
                        }
                        let inner_dst = dir.join(entry.file_name());
                        let inner_abs =
                            std::fs::canonicalize(&inner_src).unwrap_or_else(|_| inner_src.clone());
                        let rel = relative_path(&inner_dst, &inner_abs);
                        create_symlink(&rel, &inner_dst)?;
                    }
                }
            }
        }
    }

    Ok(())
}

/// Move the file `from` over `to`, also when they are on different filesystems.
fn move_file(from: &Path, to: &Path) -> Result<(), StowError> {
    match std::fs::rename(from, to) {
        // Renaming does nothing if both are hard links to the same file.
        Ok(()) if from.symlink_metadata().is_ok() => remove_file(from),
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::CrossesDevices => move_file_by_copy(from, to),
        Err(source) => Err(StowError::Io {
            path: from.to_path_buf(),
            source,
        }),
    }
}

/// Copy `from` next to `to` before replacing `to`, so that a failed copy leaves
/// both files as they were.
fn move_file_by_copy(from: &Path, to: &Path) -> Result<(), StowError> {
    let mut copy = to.as_os_str().to_owned();
    copy.push(ADOPT_COPY_SUFFIX);
    let copy = PathBuf::from(copy);

    // Fails if the name is taken, rather than overwriting a file of the user's.
    std::fs::File::create_new(&copy).map_err(|source| StowError::Io {
        path: copy.clone(),
        source,
    })?;
    let copied = std::fs::copy(from, &copy).and_then(|_| std::fs::rename(&copy, to));
    if let Err(source) = copied {
        // The first error is the one to report.
        let _ = std::fs::remove_file(&copy);
        return Err(StowError::Io {
            path: to.to_path_buf(),
            source,
        });
    }
    remove_file(from)
}

fn remove_file(path: &Path) -> Result<(), StowError> {
    std::fs::remove_file(path).map_err(|source| StowError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn move_by_copy_replaces_destination() {
        let tmp = TempDir::new().unwrap();
        let from = tmp.path().join("from");
        let to = tmp.path().join("to");
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();

        move_file_by_copy(&from, &to).unwrap();

        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_move_by_copy_keeps_both_files() {
        let tmp = TempDir::new().unwrap();
        let from = tmp.path().join("from");
        // A file cannot replace a directory.
        let to = tmp.path().join("to");
        fs::write(&from, "new").unwrap();
        fs::create_dir(&to).unwrap();

        move_file_by_copy(&from, &to).unwrap_err();

        assert_eq!(fs::read_to_string(&from).unwrap(), "new");
        assert!(to.is_dir());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn move_by_copy_keeps_file_with_name_of_copy() {
        let tmp = TempDir::new().unwrap();
        let from = tmp.path().join("from");
        let to = tmp.path().join("to");
        let taken = tmp.path().join(format!("to{ADOPT_COPY_SUFFIX}"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        fs::write(&taken, "taken").unwrap();

        move_file_by_copy(&from, &to).unwrap_err();

        assert_eq!(fs::read_to_string(&from).unwrap(), "new");
        assert_eq!(fs::read_to_string(&to).unwrap(), "old");
        assert_eq!(fs::read_to_string(&taken).unwrap(), "taken");
    }
}
