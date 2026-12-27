use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::{
    Config, StowError,
    conflict::{ConflictKind, ConflictSet},
    ignore::Patterns,
    symlink::{
        canonical, create_symlink, is_symlink, link_destination, link_destination_unfollowed,
        remove_symlink, resolve_in_stow_dir,
    },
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
        /// `dir` relative to the target directory.
        path_in_target: PathBuf,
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
                ..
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
    /// Links that will be made, with the path in a package that each leads to.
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
    fn existing_at(&self, path: &Path, stow_dir: &Path) -> Result<Existing, StowError> {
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
        Existing::at(path, stow_dir)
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

    /// Plan unfolding `dir`, a link to the directory `owner`. `path_in_target` is
    /// `dir` relative to the target directory.
    fn unfold(&mut self, dir: PathBuf, path_in_target: PathBuf, owner: PathBuf) {
        self.actions.push(Action::Unfold {
            existing_link_target: relative_path(&dir, &owner),
            path_in_target,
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

/// Returns the path of `package` in the stow directory, without the `./` or `.\`
/// that shell completion may put in front of it.
pub fn package_path(package: &str) -> &Path {
    let path = Path::new(package);
    path.strip_prefix(Component::CurDir).unwrap_or(path)
}

/// Returns the directory of `package`, whose name must not lead out of the stow
/// directory. It is resolved, unless the package is a symlink to somewhere else:
/// links have to go through the stow directory to be recognised as a package's.
fn find_package_dir(package: &str, config: &Config) -> Result<PathBuf, StowError> {
    let path = package_path(package);
    let mut components = path.components().peekable();
    if components.peek().is_none() || !components.all(|c| matches!(c, Component::Normal(_))) {
        return Err(StowError::InvalidPackageName(package.to_string()));
    }
    let package_dir = config.stow_dir.join(path);
    if !package_dir.is_dir() {
        return Err(StowError::PackageNotFound(path.display().to_string()));
    }
    // Canonicalize so relative symlink targets are computed correctly on
    // platforms where temp/home dirs involve symlinks (e.g. /var → /private/var on macOS).
    let stow_dir = canonical(&config.stow_dir);
    let resolved = canonical(&package_dir);
    if resolved.starts_with(&stow_dir) {
        Ok(resolved)
    } else {
        Ok(stow_dir.join(path))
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
    let package_dir = find_package_dir(package, config)?;
    let target_dir = canonical(&config.target_dir);

    plan_stow_dir(
        &package_dir,
        &target_dir,
        &target_dir,
        config,
        patterns,
        conflicts,
        plan,
    )
}

/// What is at a path in the target when the planned actions reach it.
enum Existing {
    Nothing,
    /// A symlink, with where it leads, as `link_destination` returns it.
    Link(PathBuf),
    Dir,
    File,
}

impl Existing {
    fn at(path: &Path, stow_dir: &Path) -> Result<Self, StowError> {
        if is_symlink(path) {
            Ok(Self::Link(link_destination(path, stow_dir)?))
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
            Self::Link(path)
        } else {
            Self::Nothing
        }
    }
}

/// Plan stowing the entries of `src_dir` into `dst_dir`, a directory in
/// `target_dir` or that directory itself.
fn plan_stow_dir(
    src_dir: &Path,
    target_dir: &Path,
    dst_dir: &Path,
    config: &Config,
    patterns: &Patterns,
    conflicts: &mut ConflictSet,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let entries = std::fs::read_dir(src_dir).map_err(|e| StowError::Io {
        path: src_dir.to_path_buf(),
        source: e,
    })?;

    let stow_dir = canonical(&config.stow_dir);

    // The target may contain the stow directory. Replacing anything in there
    // would change a package.
    let in_stow_dir =
        !plan.unfolded.contains_key(dst_dir) && is_in_stow_dir(dst_dir, &config.stow_dir);

    // A target that is itself in the stow directory was chosen by the user, so
    // links are made there.
    let would_change_package = in_stow_dir && !is_in_stow_dir(target_dir, &config.stow_dir);

    // A package that is a symlink may lead to the target itself. Adopting a file
    // into itself would delete it.
    let is_same_dir = canonical(src_dir) == canonical(dst_dir);

    let is_top_of_package = dst_dir == target_dir;

    for entry in entries {
        let entry = entry.map_err(|e| StowError::Io {
            path: src_dir.to_path_buf(),
            source: e,
        })?;
        let src_path = entry.path();
        let dst_path = dst_dir.join(entry.file_name());
        let path_in_target = path_in_target(&dst_path, target_dir);

        if patterns.should_ignore(path_in_target)
            || (is_top_of_package && patterns.should_ignore_at_top(path_in_target))
        {
            continue;
        }

        let existing = plan.existing_at(&dst_path, &config.stow_dir)?;

        let src_is_dir = src_path.is_dir() && !is_symlink(&src_path);

        match existing {
            // A directory is folded: a single link represents the entire subtree.
            Existing::Nothing if !would_change_package => plan.link(src_path, dst_path),
            Existing::Link(owner) if owner.starts_with(&stow_dir) => {
                if leads_to_package_path(&owner, &src_path, &stow_dir) {
                    // Already stowed
                } else if src_is_dir
                    && !would_change_package
                    && owner.is_dir()
                    && !is_symlink(&owner)
                    && let Some(owner_dir) = resolve_in_stow_dir(&owner, &stow_dir)
                {
                    // A different package owns this directory -- unfold and merge.
                    // If it is a symlink in that package, unstowing would not
                    // look for links to the files it leads to.
                    //
                    // With nothing to merge, unfolding could leave an empty
                    // directory that no package's links lead unstowing to.
                    if has_entries_to_stow(&src_path, path_in_target, patterns)? {
                        plan.unfold(dst_path.clone(), path_in_target.to_path_buf(), owner_dir);
                        plan_stow_dir(
                            &src_path, target_dir, &dst_path, config, patterns, conflicts, plan,
                        )?;
                    }
                } else if patterns.should_defer(path_in_target) {
                    // defer: skip
                } else if (!src_is_dir || is_gone(&owner))
                    && !in_stow_dir
                    && patterns.should_override(path_in_target)
                {
                    // A directory only replaces a link that leads nowhere.
                    plan.replace_link(src_path, dst_path);
                } else {
                    conflicts.add(dst_path, ConflictKind::OwnedByOther { owner });
                }
            }
            Existing::Dir if src_is_dir => plan_stow_dir(
                &src_path, target_dir, &dst_path, config, patterns, conflicts, plan,
            )?,
            _ if patterns.should_defer(path_in_target) => {}
            Existing::Nothing => conflicts.add(dst_path, ConflictKind::InStowDir),
            Existing::File
                if !src_is_dir
                    && config.adopt
                    && !is_same_dir
                    && dst_path.is_file()
                    && !is_in_stow_dir(&dst_path, &config.stow_dir) =>
            {
                plan.actions.push(Action::Adopt {
                    target: dst_path.clone(),
                    package_file: src_path.clone(),
                });
                plan.link(src_path, dst_path);
            }
            _ => conflicts.add(dst_path, ConflictKind::ExistingFile),
        }
    }
    Ok(())
}

/// Returns `path`, which must be in `target_dir`, relative to that directory.
fn path_in_target<'a>(path: &'a Path, target_dir: &Path) -> &'a Path {
    path.strip_prefix(target_dir)
        .expect("only paths in the target are planned")
}

/// Returns true if `dir` in a package, to be stowed at `path_in_target`, has any
/// entry that is not ignored.
fn has_entries_to_stow(
    dir: &Path,
    path_in_target: &Path,
    patterns: &Patterns,
) -> Result<bool, StowError> {
    let io_error = |source| StowError::Io {
        path: dir.to_path_buf(),
        source,
    };
    for entry in std::fs::read_dir(dir).map_err(io_error)? {
        let name = entry.map_err(io_error)?.file_name();
        if !patterns.should_ignore(&path_in_target.join(name)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Returns true if `path` resolves to somewhere inside `stow_dir`, as it does
/// when one of its parents is a folded directory. Such a file belongs to a package.
fn is_in_stow_dir(path: &Path, stow_dir: &Path) -> bool {
    canonical(path).starts_with(canonical(stow_dir))
}

/// Returns true if a link that leads to `destination` belongs to the package
/// that has `src_path`. `stow_dir` must be canonical.
///
/// Older versions linked to what a symlink in a package resolves to, so a link
/// that ends at the same file in the stow directory counts too. Outside it, two
/// packages may lead to the same file, and the link may be the user's own.
fn leads_to_package_path(destination: &Path, src_path: &Path, stow_dir: &Path) -> bool {
    let resolved = canonical(src_path);
    destination == src_path
        || (resolved.starts_with(stow_dir) && canonical(destination) == resolved)
}

/// Add the actions for unstowing `packages` to `plan`, including the removal of
/// the directories that this leaves empty.
pub fn plan_unstow(
    packages: &[String],
    config: &Config,
    patterns: &Patterns,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let target_dir = canonical(&config.target_dir);
    for package in packages {
        let package_dir = find_package_dir(package, config)?;
        plan_unstow_dir(
            &package_dir,
            &package_dir,
            &target_dir,
            &target_dir,
            config,
            patterns,
            plan,
        )?;
    }
    plan.remove_emptied_dirs(&target_dir);
    Ok(())
}

/// Plan unstowing `src_dir`, a directory in the package at `package_dir`, from
/// `dst_dir`, a directory in `target_dir` or that directory itself.
fn plan_unstow_dir(
    package_dir: &Path,
    src_dir: &Path,
    target_dir: &Path,
    dst_dir: &Path,
    config: &Config,
    patterns: &Patterns,
    plan: &mut StowPlan,
) -> Result<(), StowError> {
    let Ok(read) = std::fs::read_dir(src_dir) else {
        return Ok(());
    };
    let stow_dir = canonical(&config.stow_dir);

    for entry in read {
        let entry = entry.map_err(|e| StowError::Io {
            path: src_dir.to_path_buf(),
            source: e,
        })?;
        let src_path = entry.path();
        let dst_path = dst_dir.join(entry.file_name());
        if patterns.should_ignore(path_in_target(&dst_path, target_dir)) {
            continue;
        }

        if is_symlink(&dst_path) {
            // Older versions linked to what a symlink in a package resolves to.
            // A link that names a symlink in another package is that package's,
            // even if it ends at this file.
            let destination = destination_for_package(&dst_path, package_dir, &stow_dir)?;
            if destination.starts_with(&stow_dir)
                && (destination == src_path
                    || resolve_in_stow_dir(&src_path, &stow_dir).as_ref() == Some(&destination))
            {
                plan.unlink(dst_path);
            }
        } else if src_path.is_dir() && !is_symlink(&src_path) && dst_path.is_dir() {
            plan_unstow_dir(
                package_dir,
                &src_path,
                target_dir,
                &dst_path,
                config,
                patterns,
                plan,
            )?;
        }
    }
    plan_unlink_gone(package_dir, target_dir, dst_dir, config, patterns, plan);
    Ok(())
}

/// Returns where the symlink at `path` leads, like `link_destination`, when
/// unstowing the package at `package_dir`. `stow_dir` must be canonical.
///
/// For a package that is a symlink, older versions linked straight to the
/// directory it leads to. Such a link is returned as if it went through the stow
/// directory.
fn destination_for_package(
    path: &Path,
    package_dir: &Path,
    stow_dir: &Path,
) -> Result<PathBuf, StowError> {
    let destination = link_destination(path, stow_dir)?;
    let resolved_package = canonical(package_dir);
    if destination.starts_with(stow_dir) || resolved_package.starts_with(stow_dir) {
        return Ok(destination);
    }
    // The package may lead to a directory that contains the target. Links in
    // there may be the package's own files.
    if canonical(path.parent().unwrap_or(path)).starts_with(&resolved_package) {
        return Ok(destination);
    }
    Ok(
        match link_destination_unfollowed(path)?.strip_prefix(&resolved_package) {
            Ok(inside) => package_dir.join(inside),
            Err(_) => destination,
        },
    )
}

/// Plan removing the links in and near `dst_dir`, a directory in `target_dir` or
/// that directory itself, that lead to files gone from the package at
/// `package_dir`.
///
/// Links may also be left in a directory that is gone from the package. Finding
/// all of those would take a walk of the whole target, which is often a home
/// directory. This only looks in the directories directly in `dst_dir`, and
/// further down from those that turn out to hold such links.
fn plan_unlink_gone(
    package_dir: &Path,
    target_dir: &Path,
    dst_dir: &Path,
    config: &Config,
    patterns: &Patterns,
    plan: &mut StowPlan,
) {
    let stow_dir = canonical(&config.stow_dir);
    let mut dirs = vec![dst_dir.to_path_buf()];

    while let Some(dir) = dirs.pop() {
        // Links in the stow directory are part of a package.
        if is_in_stow_dir(&dir, &stow_dir) {
            continue;
        }
        // Most of what is here has nothing to do with bestow, so what cannot be
        // read is no reason to fail.
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        let mut has_gone_links = false;

        for entry in entries.flatten() {
            let path = entry.path();
            let path_in_target = path_in_target(&path, target_dir);
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if patterns.should_ignore(path_in_target) {
                continue;
            }
            if file_type.is_symlink() {
                if leads_to_gone_file(&path, package_dir, &stow_dir) {
                    plan.unlink(path);
                    has_gone_links = true;
                }
            } else if file_type.is_dir() {
                // Unstowing visits the directories that the package still has.
                let src_path = package_dir.join(path_in_target);
                if !src_path.is_dir() || is_symlink(&src_path) {
                    subdirs.push(path);
                }
            }
        }
        if has_gone_links || dir == dst_dir {
            dirs.append(&mut subdirs);
        }
    }
}

/// Returns true if the symlink at `path` leads to a file gone from the package at
/// `package_dir`. `stow_dir` must be canonical.
fn leads_to_gone_file(path: &Path, package_dir: &Path, stow_dir: &Path) -> bool {
    destination_for_package(path, package_dir, stow_dir).is_ok_and(|destination| {
        destination.starts_with(stow_dir)
            && destination.starts_with(package_dir)
            && is_gone(&destination)
    })
}

/// Returns true if nothing is at `path`, not even a broken symlink. A path that we
/// may not look at is not known to be gone.
fn is_gone(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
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
                path_in_target,
                existing_link_target,
            } => {
                // Resolve the existing target dir, but keep the links in the
                // stow directory if the package is a symlink. Joining an
                // absolute path replaces the parent.
                let parent = dir.parent().unwrap_or(Path::new("."));
                let abs_target = parent.join(existing_link_target);
                let abs_target = resolve_in_stow_dir(&abs_target, &config.stow_dir)
                    .unwrap_or_else(|| canonical(&abs_target));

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
                        if patterns.should_ignore(&path_in_target.join(entry.file_name())) {
                            continue;
                        }
                        let inner_src = entry.path();
                        let inner_dst = dir.join(entry.file_name());
                        let rel = relative_path(&inner_dst, &inner_src);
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
