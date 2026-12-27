use std::path::{Component, Path, PathBuf};

use crate::StowError;

/// Create a symlink at `dst` pointing to `src`.
pub fn create_symlink(src: &Path, dst: &Path) -> Result<(), StowError> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).map_err(|e| StowError::Io {
            path: dst.to_path_buf(),
            source: e,
        })
    }
    #[cfg(windows)]
    {
        // On Windows, we need to distinguish file vs dir symlinks.
        // Requires Developer Mode or elevated privileges.
        // A relative `src` is relative to the link, not the working directory.
        let resolved = dst.parent().unwrap_or(Path::new("")).join(src);
        if resolved.is_dir() {
            std::os::windows::fs::symlink_dir(src, dst).map_err(|e| StowError::Io {
                path: dst.to_path_buf(),
                source: e,
            })
        } else {
            std::os::windows::fs::symlink_file(src, dst).map_err(|e| StowError::Io {
                path: dst.to_path_buf(),
                source: e,
            })
        }
    }
}

/// Remove the symlink at `path`, not what it points to.
pub fn remove_symlink(path: &Path) -> Result<(), StowError> {
    #[cfg(windows)]
    let result = {
        use std::os::windows::fs::FileTypeExt;

        // Windows refuses to delete a directory symlink as a file.
        path.symlink_metadata().and_then(|metadata| {
            if metadata.file_type().is_symlink_dir() {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            }
        })
    };
    #[cfg(not(windows))]
    let result = std::fs::remove_file(path);

    result.map_err(|source| StowError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Read the target of a symlink.
pub fn read_link_target(path: &Path) -> Result<PathBuf, StowError> {
    std::fs::read_link(path).map_err(|e| StowError::Io {
        path: path.to_path_buf(),
        source: e,
    })
}

/// Returns true if `path` is a symlink (does not follow the link).
pub fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// Returns where the symlink at `path` leads.
///
/// A link into `stow_dir` is followed only that far, even if it names another
/// symlink there, as that one is part of a package. Any other link is fully
/// resolved.
pub fn link_destination(path: &Path, stow_dir: &Path) -> Result<PathBuf, StowError> {
    // Joining an absolute link target replaces the parent.
    let named = path
        .parent()
        .unwrap_or(Path::new("."))
        .join(read_link_target(path)?);

    if let (Some(parent), Some(name)) = (named.parent(), named.file_name()) {
        let in_real_dir = canonical(parent).join(name);
        if in_real_dir.starts_with(canonical(stow_dir)) {
            return Ok(in_real_dir);
        }
    }
    Ok(canonical(&named))
}

/// Resolve all symlinks in `path`. What does not exist is kept by name, below
/// the resolved path of the nearest parent that does.
pub fn canonical(path: &Path) -> PathBuf {
    let nearest_existing = path.ancestors().find_map(|ancestor| {
        let resolved = std::fs::canonicalize(ancestor).ok()?;
        Some((resolved, path.strip_prefix(ancestor).ok()?))
    });
    let Some((mut resolved, missing)) = nearest_existing else {
        return path.to_path_buf();
    };
    for component in missing.components() {
        // Keeping `..` would make a path that leads out of a directory look
        // like one inside it.
        if component == Component::ParentDir {
            resolved.pop();
        } else {
            resolved.push(component);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn canonical_resolves_parents_of_missing_path() {
        let tmp = TempDir::new().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();

        let resolve = |path: &str| canonical(&tmp.path().join(path));

        assert_eq!(resolve("dir/../gone/file"), root.join("gone/file"));
        assert_eq!(resolve("dir/gone/../../file"), root.join("file"));
    }
}
