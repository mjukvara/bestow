use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use bestow::{
    Config, Operation, StowError,
    conflict::{Conflict, ConflictKind},
    ignore::Patterns,
    run,
};

fn make_config(stow_dir: &Path, target_dir: &Path) -> Config {
    Config {
        stow_dir: stow_dir.to_path_buf(),
        target_dir: target_dir.to_path_buf(),
        operation: Operation::Stow,
        dry_run: false,
        adopt: false,
        verbose: 0,
    }
}

fn empty_patterns() -> Patterns {
    Patterns::new(&[], &[], &[]).unwrap()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn test_conflict_existing_file() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/file.txt"), "package version");
    // Pre-existing file in target
    write_file(&target_dir.join("file.txt"), "existing version");

    let config = make_config(&stow_dir, &target_dir);
    let result = run(&config, &["pkg".to_string()], &empty_patterns());

    assert!(
        matches!(result, Err(StowError::Conflicts(_))),
        "should report conflict"
    );
    // Original file should be untouched
    assert_eq!(
        fs::read_to_string(target_dir.join("file.txt")).unwrap(),
        "existing version"
    );
}

/// Create `stow` and `target` directories in `tmp`, and a config that adopts.
fn adopt_config(tmp: &TempDir) -> Config {
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    Config {
        adopt: true,
        ..make_config(&stow_dir, &target_dir)
    }
}

fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata().unwrap().file_type().is_symlink()
}

#[test]
fn test_adopt_moves_target_file_into_package() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/file.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&package_file, "package version");
    write_file(&target_file, "existing version");

    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(!is_symlink(&package_file));
    assert!(is_symlink(&target_file));
    assert_eq!(
        fs::read_to_string(&package_file).unwrap(),
        "existing version"
    );
    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
}

#[test]
fn test_adopt_dry_run_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let config = Config {
        dry_run: true,
        ..adopt_config(&tmp)
    };
    let package_file = config.stow_dir.join("pkg/file.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&package_file, "package version");
    write_file(&target_file, "existing version");

    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(!is_symlink(&target_file));
    assert_eq!(
        fs::read_to_string(&package_file).unwrap(),
        "package version"
    );
    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
}

#[test]
fn test_adopt_hard_link_to_package_file() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/file.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&package_file, "shared");
    fs::hard_link(&package_file, &target_file).unwrap();

    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(is_symlink(&target_file));
    assert_eq!(fs::read_to_string(&target_file).unwrap(), "shared");
}

/// The other package's file looks like a regular file in the target, because
/// only the directory above it is a link.
#[test]
fn test_adopt_leaves_files_of_other_packages() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let file_a = config.stow_dir.join("pkgA/bin/tool");
    let file_b = config.stow_dir.join("pkgB/bin/tool");
    write_file(&file_a, "tool from pkgA");
    write_file(&file_b, "tool from pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let result = run(&config, &["pkgB".to_string()], &empty_patterns());

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "tool from pkgA");
    assert_eq!(fs::read_to_string(&file_b).unwrap(), "tool from pkgB");
}

#[cfg(unix)]
#[test]
fn test_adopt_reports_foreign_symlink() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/file.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&package_file, "package version");
    write_file(&tmp.path().join("elsewhere.txt"), "elsewhere");
    std::os::unix::fs::symlink("../elsewhere.txt", &target_file).unwrap();

    let result = run(&config, &["pkg".to_string()], &empty_patterns());

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_eq!(fs::read_to_string(&target_file).unwrap(), "elsewhere");
    assert_eq!(
        fs::read_to_string(&package_file).unwrap(),
        "package version"
    );
}

/// The package's file may itself be a link, which the adopted file replaces.
#[cfg(unix)]
#[test]
fn test_adopt_replaces_symlink_in_package() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/file.txt");
    let linked_file = tmp.path().join("elsewhere.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&linked_file, "elsewhere");
    fs::create_dir_all(config.stow_dir.join("pkg")).unwrap();
    std::os::unix::fs::symlink(&linked_file, &package_file).unwrap();
    write_file(&target_file, "existing version");

    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
    assert!(!is_symlink(&package_file));
    assert_eq!(fs::read_to_string(&linked_file).unwrap(), "elsewhere");
}

/// The second time, the link that the first one plans is the package's own.
#[cfg(unix)]
#[test]
fn test_adopt_into_symlink_of_package_named_twice() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/link");
    let target_file = config.target_dir.join("link");
    write_file(&config.stow_dir.join("pkg/file"), "package version");
    std::os::unix::fs::symlink("file", &package_file).unwrap();
    write_file(&target_file, "existing version");

    let packages = ["pkg".to_string(), "pkg".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    assert!(is_symlink(&target_file));
    assert_eq!(
        fs::read_to_string(&package_file).unwrap(),
        "existing version"
    );
}

/// Create a package, and files next to the stow directory, which is in the
/// target as it is by default. Returns the config and the files.
///
/// The package holds no files, as those would be a conflict when the target is
/// stowed into itself.
fn adopt_config_in_target(tmp: &TempDir) -> (Config, [PathBuf; 2]) {
    let config = Config {
        target_dir: tmp.path().to_path_buf(),
        ..adopt_config(tmp)
    };
    fs::create_dir_all(config.stow_dir.join("pkg/bin")).unwrap();
    let files = [
        tmp.path().join("notes.txt"),
        tmp.path().join("dir/deep.txt"),
    ];
    for file in &files {
        write_file(file, "contents");
    }
    (config, files)
}

fn assert_untouched(files: &[PathBuf]) {
    for file in files {
        assert!(!is_symlink(file), "{}", file.display());
        assert_eq!(fs::read_to_string(file).unwrap(), "contents");
    }
}

#[test]
fn test_package_name_leading_out_of_stow_dir_is_refused() {
    let tmp = TempDir::new().unwrap();
    let (stow, files) = adopt_config_in_target(&tmp);
    let absolute = tmp.path().to_str().unwrap();

    for operation in [Operation::Stow, Operation::Unstow, Operation::Restow] {
        let config = Config {
            operation,
            stow_dir: stow.stow_dir.clone(),
            target_dir: stow.target_dir.clone(),
            ..stow
        };
        for name in ["..", "../", "pkg/../..", absolute, ".", "./", "./..", ""] {
            // The valid package before it must not be stowed either.
            let packages = ["pkg".to_string(), name.to_string()];
            let result = run(&config, &packages, &empty_patterns());

            assert!(
                matches!(&result, Err(StowError::InvalidPackageName(n)) if n == name),
                "{operation:?} {name:?}: {result:?}"
            );
            assert_untouched(&files);
            assert!(!tmp.path().join("bin").exists());
        }
    }
}

/// Bash completes a package name to `pkg/`, and PowerShell to `.\pkg`.
#[test]
fn test_package_name_from_shell_completion() {
    let mut names = vec!["pkg/", "./pkg", "./pkg/"];
    if cfg!(windows) {
        names.extend([r"pkg\", r".\pkg", r".\pkg\"]);
    }
    let tmp = TempDir::new().unwrap();
    let (stow, _) = adopt_config_in_target(&tmp);
    let link = tmp.path().join("bin");
    let run_operation = |operation, name: &str| {
        let config = Config {
            operation,
            stow_dir: stow.stow_dir.clone(),
            target_dir: stow.target_dir.clone(),
            ..stow
        };
        run(&config, &[name.to_string()], &empty_patterns())
            .unwrap_or_else(|e| panic!("{operation:?} {name:?}: {e}"));
    };

    for name in names {
        // The second time finds the links of the first.
        for operation in [Operation::Stow, Operation::Stow, Operation::Restow] {
            run_operation(operation, name);
            assert_eq!(
                fs::read_link(&link).unwrap(),
                Path::new("stow").join("pkg").join("bin")
            );
        }
        run_operation(Operation::Unstow, name);
        assert!(link.symlink_metadata().is_err(), "{name:?}");
    }
}

#[cfg(unix)]
#[test]
fn test_adopt_keeps_files_of_package_that_is_link_to_target() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let files = ["notes.txt", "dir/deep.txt"].map(|file| config.target_dir.join(file));
    for file in &files {
        write_file(file, "contents");
    }
    std::os::unix::fs::symlink("../target", config.stow_dir.join("link")).unwrap();

    let result = run(&config, &["link".to_string()], &empty_patterns());

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_untouched(&files);
}

/// Replacing the link with the file it leads to loses nothing.
#[cfg(unix)]
#[test]
fn test_adopt_file_that_package_links_to() {
    let tmp = TempDir::new().unwrap();
    let config = adopt_config(&tmp);
    let package_file = config.stow_dir.join("pkg/file.txt");
    let target_file = config.target_dir.join("file.txt");
    write_file(&target_file, "existing version");
    fs::create_dir_all(config.stow_dir.join("pkg")).unwrap();
    std::os::unix::fs::symlink(&target_file, &package_file).unwrap();

    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(!is_symlink(&package_file));
    assert!(is_symlink(&target_file));
    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
}

#[test]
fn test_conflict_multiple_reported_at_once() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/a.txt"), "a");
    write_file(&stow_dir.join("pkg/b.txt"), "b");
    write_file(&target_dir.join("a.txt"), "existing a");
    write_file(&target_dir.join("b.txt"), "existing b");

    let config = make_config(&stow_dir, &target_dir);
    let result = run(&config, &["pkg".to_string()], &empty_patterns());

    match result {
        Err(StowError::Conflicts(cs)) => {
            assert!(cs.conflicts.len() >= 2, "should report both conflicts");
        }
        other => panic!("expected conflicts, got: {:?}", other),
    }
}

#[test]
fn test_defer_skips_conflict() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    // Stow pkgA first
    write_file(&stow_dir.join("pkgA/bin/tool"), "tool");
    let config = Config {
        stow_dir: stow_dir.clone(),
        target_dir: target_dir.clone(),
        operation: Operation::Stow,
        dry_run: false,
        adopt: false,
        verbose: 0,
    };
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    // Now stow pkgB which would conflict — defer matching files
    write_file(&stow_dir.join("pkgB/bin/tool"), "tool from pkgB");
    let patterns = Patterns::new(&[], &["tool".to_string()], &[]).unwrap();
    let config = Config {
        stow_dir: stow_dir.clone(),
        target_dir: target_dir.clone(),
        operation: Operation::Stow,
        dry_run: false,
        adopt: false,
        verbose: 0,
    };
    // Should not error due to defer
    run(&config, &["pkgB".to_string()], &patterns).unwrap();
}

fn override_patterns(regex: &str) -> Patterns {
    Patterns::new(&[], &[], &[regex.to_string()]).unwrap()
}

/// Create `stow` and `target` directories in `tmp`, and a config for them.
fn stow_config(tmp: &TempDir) -> Config {
    Config {
        adopt: false,
        ..adopt_config(tmp)
    }
}

#[test]
fn test_override_replaces_link_of_other_package() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let file_a = config.stow_dir.join("pkgA/tool");
    let target_file = config.target_dir.join("tool");
    write_file(&file_a, "tool from pkgA");
    write_file(&config.stow_dir.join("pkgB/tool"), "tool from pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    run(&config, &["pkgB".to_string()], &override_patterns("tool")).unwrap();

    assert!(is_symlink(&target_file));
    assert_eq!(fs::read_to_string(&target_file).unwrap(), "tool from pkgB");
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "tool from pkgA");
}

/// The other package's file looks like a regular file in the target, because
/// only the directory above it is a link.
#[test]
fn test_override_replaces_file_in_folded_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let file_a = config.stow_dir.join("pkgA/bin/tool");
    let target_bin = config.target_dir.join("bin");
    write_file(&file_a, "tool from pkgA");
    write_file(&config.stow_dir.join("pkgA/bin/other"), "other");
    write_file(&config.stow_dir.join("pkgB/bin/tool"), "tool from pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    run(&config, &["pkgB".to_string()], &override_patterns("tool")).unwrap();

    assert_eq!(
        fs::read_to_string(target_bin.join("tool")).unwrap(),
        "tool from pkgB"
    );
    assert_eq!(
        fs::read_to_string(target_bin.join("other")).unwrap(),
        "other"
    );
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "tool from pkgA");
}

#[test]
fn test_override_replaces_file_deeper_in_folded_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let file_a = config.stow_dir.join("pkgA/a/b/tool");
    write_file(&file_a, "tool from pkgA");
    write_file(&config.stow_dir.join("pkgB/a/b/tool"), "tool from pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    run(&config, &["pkgB".to_string()], &override_patterns("tool")).unwrap();

    assert_eq!(
        fs::read_to_string(config.target_dir.join("a/b/tool")).unwrap(),
        "tool from pkgB"
    );
    assert!(!is_symlink(&file_a));
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "tool from pkgA");
}

/// Like the above, but the other package's file is itself a link into the stow
/// directory, so it looks like a link that a package owns in the target.
#[cfg(unix)]
#[test]
fn test_override_replaces_symlink_deeper_in_folded_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let link_a = config.stow_dir.join("pkgA/a/b/tool");
    write_file(&config.stow_dir.join("pkgA/real"), "tool from pkgA");
    write_file(&config.stow_dir.join("pkgA/a/b/other"), "other");
    std::os::unix::fs::symlink("../../real", &link_a).unwrap();
    write_file(&config.stow_dir.join("pkgB/a/b/tool"), "tool from pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    run(&config, &["pkgB".to_string()], &override_patterns("tool")).unwrap();

    assert_eq!(
        fs::read_to_string(config.target_dir.join("a/b/tool")).unwrap(),
        "tool from pkgB"
    );
    assert_eq!(fs::read_link(&link_a).unwrap(), Path::new("../../real"));
}

#[test]
fn test_file_deeper_in_folded_directory_blocks_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    write_file(&config.stow_dir.join("pkgA/a/b/conf"), "conf from pkgA");
    write_file(&config.stow_dir.join("pkgB/a/b/conf/file"), "file");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let result = run(&config, &["pkgB".to_string()], &empty_patterns());

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert!(is_symlink(&config.target_dir.join("a")));

    let defer = Patterns::new(&[], &["conf".to_string()], &[]).unwrap();
    run(&config, &["pkgB".to_string()], &defer).unwrap();

    assert_eq!(
        fs::read_to_string(config.target_dir.join("a/b/conf")).unwrap(),
        "conf from pkgA"
    );
}

#[test]
fn test_defer_skips_directory_blocked_by_linked_file() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    write_file(&config.stow_dir.join("pkgA/conf"), "conf from pkgA");
    write_file(&config.stow_dir.join("pkgB/conf/file"), "file");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let defer = Patterns::new(&[], &["conf".to_string()], &[]).unwrap();
    run(&config, &["pkgB".to_string()], &defer).unwrap();

    assert_eq!(
        fs::read_to_string(config.target_dir.join("conf")).unwrap(),
        "conf from pkgA"
    );
}

/// Stow pkgA with the same file name in two directories, and add a pkgB that has
/// both files too.
fn stow_same_name_in_two_dirs(config: &Config) {
    for package in ["pkgA", "pkgB"] {
        for dir in ["bin", "lib"] {
            write_file(&config.stow_dir.join(package).join(dir).join("x"), package);
        }
    }
    run(config, &["pkgA".to_string()], &empty_patterns()).unwrap();
}

fn assert_only_conflict(result: Result<(), StowError>, path: &Path) {
    let Err(StowError::Conflicts(set)) = result else {
        panic!("expected a conflict, got: {result:?}");
    };
    let paths: Vec<_> = set.conflicts.iter().map(|c| c.target.as_path()).collect();
    assert_eq!(paths, [path]);
}

#[test]
fn test_override_matches_path_in_target() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_dir = fs::canonicalize(&config.target_dir).unwrap();
    let pkg_b = ["pkgB".to_string()];
    stow_same_name_in_two_dirs(&config);

    let result = run(&config, &pkg_b, &override_patterns("^bin/x$"));
    assert_only_conflict(result, &target_dir.join("lib/x"));

    run(&config, &pkg_b, &override_patterns("^(bin|lib)/x$")).unwrap();
    for path in ["bin/x", "lib/x"] {
        assert_eq!(fs::read_to_string(target_dir.join(path)).unwrap(), "pkgB");
    }
}

#[test]
fn test_defer_matches_path_in_target() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_dir = fs::canonicalize(&config.target_dir).unwrap();
    let pkg_b = ["pkgB".to_string()];
    let defer = |regex: &str| Patterns::new(&[], &[regex.to_string()], &[]).unwrap();
    stow_same_name_in_two_dirs(&config);

    let result = run(&config, &pkg_b, &defer("bin/"));
    assert_only_conflict(result, &target_dir.join("lib/x"));

    run(&config, &pkg_b, &defer("^(bin|lib)/")).unwrap();
    for path in ["bin/x", "lib/x"] {
        assert_eq!(fs::read_to_string(target_dir.join(path)).unwrap(), "pkgA");
    }
}

#[test]
fn test_override_matches_name_in_any_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    stow_same_name_in_two_dirs(&config);

    run(&config, &["pkgB".to_string()], &override_patterns("^x$")).unwrap();

    for path in ["bin/x", "lib/x"] {
        let content = fs::read_to_string(config.target_dir.join(path)).unwrap();
        assert_eq!(content, "pkgB");
    }
}

/// Where the target directory itself is does not matter.
#[test]
fn test_override_does_not_match_path_of_target() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_name = config.target_dir.file_name().unwrap().to_str().unwrap();
    write_file(&config.stow_dir.join("pkgA/x"), "pkgA");
    write_file(&config.stow_dir.join("pkgB/x"), "pkgB");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let patterns = override_patterns(target_name);
    let result = run(&config, &["pkgB".to_string()], &patterns);

    assert!(matches!(result, Err(StowError::Conflicts(_))));
}

#[test]
fn test_override_reports_regular_file() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_file = config.target_dir.join("file.txt");
    write_file(&config.stow_dir.join("pkg/file.txt"), "package version");
    write_file(&target_file, "existing version");

    let result = run(&config, &["pkg".to_string()], &override_patterns("file"));

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert!(!is_symlink(&target_file));
    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
}

#[cfg(unix)]
#[test]
fn test_override_replaces_link_to_file_gone_from_package() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_file = config.target_dir.join("file.txt");
    fs::create_dir_all(config.stow_dir.join("pkgA")).unwrap();
    std::os::unix::fs::symlink("../stow/pkgA/file.txt", &target_file).unwrap();
    write_file(&config.stow_dir.join("pkgB/file.txt"), "from pkgB");

    run(&config, &["pkgB".to_string()], &override_patterns("file")).unwrap();

    assert_eq!(fs::read_to_string(&target_file).unwrap(), "from pkgB");
}

/// Stow `file.txt` from a package, and then remove that package.
fn stow_and_remove_package(config: &Config) {
    let package_dir = config.stow_dir.join("removed");
    write_file(&package_dir.join("file.txt"), "from removed package");
    run(config, &["removed".to_string()], &empty_patterns()).unwrap();
    fs::remove_dir_all(package_dir).unwrap();
}

#[test]
fn test_override_replaces_link_into_removed_package() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    stow_and_remove_package(&config);
    write_file(&config.stow_dir.join("pkg/file.txt"), "from pkg");

    run(&config, &["pkg".to_string()], &override_patterns("file")).unwrap();

    let target_file = config.target_dir.join("file.txt");
    assert_eq!(fs::read_to_string(target_file).unwrap(), "from pkg");
}

#[test]
fn test_override_replaces_link_to_directory_that_is_gone() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let dir_a = config.stow_dir.join("pkgA/conf");
    let target_dir = config.target_dir.join("conf");
    write_file(&dir_a.join("a"), "a");
    write_file(&config.stow_dir.join("pkgB/conf/b"), "b");
    write_file(&config.stow_dir.join("pkgC/conf/c"), "c");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();
    fs::remove_dir_all(dir_a).unwrap();

    let packages = ["pkgB".to_string(), "pkgC".to_string()];
    let result = run(&config, &packages, &empty_patterns());
    assert!(matches!(result, Err(StowError::Conflicts(_))));

    run(&config, &packages, &override_patterns("^conf$")).unwrap();

    assert_eq!(fs::read_to_string(target_dir.join("b")).unwrap(), "b");
    assert_eq!(fs::read_to_string(target_dir.join("c")).unwrap(), "c");
}

/// The file that the link leads to would no longer be in the target.
#[test]
fn test_override_does_not_replace_linked_file_with_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_file = config.target_dir.join("conf");
    write_file(&config.stow_dir.join("pkgA/conf"), "conf from pkgA");
    write_file(&config.stow_dir.join("pkgB/conf/file"), "file");
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let patterns = override_patterns("^conf$");
    let result = run(&config, &["pkgB".to_string()], &patterns);

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_eq!(fs::read_to_string(target_file).unwrap(), "conf from pkgA");
}

#[test]
fn test_link_into_removed_package_is_reported_as_owned() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    stow_and_remove_package(&config);
    write_file(&config.stow_dir.join("pkg/file.txt"), "from pkg");

    let result = run(&config, &["pkg".to_string()], &empty_patterns());

    let Err(StowError::Conflicts(conflicts)) = result else {
        panic!("expected a conflict, got {result:?}");
    };
    assert!(matches!(
        conflicts.conflicts[..],
        [Conflict {
            kind: ConflictKind::OwnedByOther { .. },
            ..
        }]
    ));
    assert!(is_symlink(&config.target_dir.join("file.txt")));
}

#[cfg(unix)]
#[test]
fn test_override_reports_foreign_symlink() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_file = config.target_dir.join("file.txt");
    write_file(&config.stow_dir.join("pkg/file.txt"), "package version");
    write_file(&tmp.path().join("elsewhere.txt"), "elsewhere");
    std::os::unix::fs::symlink("../elsewhere.txt", &target_file).unwrap();

    let result = run(&config, &["pkg".to_string()], &override_patterns("file"));

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_eq!(fs::read_to_string(&target_file).unwrap(), "elsewhere");
}

#[test]
fn test_override_reports_file_blocking_directory() {
    let tmp = TempDir::new().unwrap();
    let config = stow_config(&tmp);
    let target_file = config.target_dir.join("conf");
    write_file(&config.stow_dir.join("pkg/conf/file.txt"), "package");
    write_file(&target_file, "existing version");

    let result = run(&config, &["pkg".to_string()], &override_patterns("conf"));

    assert!(matches!(result, Err(StowError::Conflicts(_))));
    assert_eq!(
        fs::read_to_string(&target_file).unwrap(),
        "existing version"
    );
}

/// Create a package `shell` with `file` at the path of the stow directory in the
/// target, and a package `q`. Returns a config whose target holds the stow
/// directory, and the path that `file` has in there.
fn config_with_package_over_stow_dir(tmp: &TempDir, file: &str) -> (Config, PathBuf) {
    let config = Config {
        target_dir: tmp.path().to_path_buf(),
        ..stow_config(tmp)
    };
    write_file(&config.stow_dir.join("shell/stow").join(file), "from shell");
    write_file(&config.stow_dir.join("q/bin/tool"), "from q");
    let path = fs::canonicalize(&config.stow_dir).unwrap().join(file);
    (config, path)
}

#[test]
fn test_no_links_are_made_in_stow_dir() {
    for (file, conflict) in [("q/bin/extra", "q/bin/extra"), ("new/file", "new")] {
        let tmp = TempDir::new().unwrap();
        let (config, _) = config_with_package_over_stow_dir(&tmp, file);
        let conflict = fs::canonicalize(&config.stow_dir).unwrap().join(conflict);
        let shell = ["shell".to_string()];

        let result = run(&config, &shell, &empty_patterns());

        assert_only_conflict(result, &conflict);
        assert!(conflict.symlink_metadata().is_err(), "{file}");

        let defer = Patterns::new(&[], &["^stow/".to_string()], &[]).unwrap();
        run(&config, &shell, &defer).unwrap();
        assert!(conflict.symlink_metadata().is_err(), "{file}");
    }
}

#[test]
fn test_links_are_made_in_target_inside_stow_dir() {
    let tmp = TempDir::new().unwrap();
    let mut config = stow_config(&tmp);
    config.target_dir = config.stow_dir.join("out");
    fs::create_dir_all(config.target_dir.join("lib")).unwrap();
    write_file(&config.stow_dir.join("p/bin/one"), "one");
    write_file(&config.stow_dir.join("p/lib/deep"), "deep");
    write_file(&config.stow_dir.join("q/bin/two"), "two");

    // The second package unfolds the first one's directory.
    for package in ["p", "q"] {
        run(&config, &[package.to_string()], &empty_patterns()).unwrap();
    }

    for link in ["bin/one", "bin/two", "lib/deep"] {
        assert!(is_symlink(&config.target_dir.join(link)), "{link}");
    }
}

#[test]
fn test_adopt_leaves_files_in_stow_dir() {
    let tmp = TempDir::new().unwrap();
    let (mut config, tool) = config_with_package_over_stow_dir(&tmp, "q/bin/tool");
    config.adopt = true;

    let result = run(&config, &["shell".to_string()], &empty_patterns());

    assert_only_conflict(result, &tool);
    assert!(!is_symlink(&tool));
    assert_eq!(fs::read_to_string(&tool).unwrap(), "from q");
    let in_shell = config.stow_dir.join("shell/stow/q/bin/tool");
    assert_eq!(fs::read_to_string(in_shell).unwrap(), "from shell");
}

/// A symlink in a package looks like another package's link.
#[cfg(unix)]
#[test]
fn test_links_in_stow_dir_are_not_replaced() {
    // The first would be replaced, and the second unfolded.
    for (file, link, leads_to) in [
        ("q/link", "q/link", "bin/tool"),
        ("q/dir/x", "q/dir", "bin"),
    ] {
        let tmp = TempDir::new().unwrap();
        let (config, _) = config_with_package_over_stow_dir(&tmp, file);
        let link = fs::canonicalize(&config.stow_dir).unwrap().join(link);
        std::os::unix::fs::symlink(leads_to, &link).unwrap();

        let result = run(&config, &["shell".to_string()], &override_patterns(""));

        assert_only_conflict(result, &link);
        assert_eq!(fs::read_link(&link).unwrap(), Path::new(leads_to));
    }
}
