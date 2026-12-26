use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use bestow::{Config, Operation, StowError, ignore::Patterns, run};

fn make_config(stow_dir: &Path, target_dir: &Path, op: Operation) -> Config {
    Config {
        stow_dir: stow_dir.to_path_buf(),
        target_dir: target_dir.to_path_buf(),
        operation: op,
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

/// Check a path is a symlink
fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[test]
fn test_basic_stow_single_package() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    // Create package: pkg/bin/hello
    write_file(&stow_dir.join("pkg/bin/hello"), "hello");
    write_file(&stow_dir.join("pkg/.bashrc"), "# bashrc");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    // After stowing, target/bin should be a symlink (tree folding)
    let bin_link = target_dir.join("bin");
    assert!(
        is_symlink(&bin_link),
        "bin should be a dir symlink (folded)"
    );

    // .bashrc should be a symlink
    let bashrc = target_dir.join(".bashrc");
    assert!(is_symlink(&bashrc), ".bashrc should be symlinked");
}

#[test]
fn test_stow_creates_relative_symlinks() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/file.txt"), "content");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    let link = target_dir.join("file.txt");
    assert!(is_symlink(&link));
    let target = fs::read_link(&link).unwrap();
    // Should be a relative path, not absolute
    assert!(
        target.is_relative(),
        "symlink should be relative, got: {}",
        target.display()
    );
}

#[test]
fn test_stow_multiple_packages_tree_unfolding() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    // Two packages share bin/
    write_file(&stow_dir.join("pkgA/bin/foo"), "foo");
    write_file(&stow_dir.join("pkgB/bin/bar"), "bar");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(
        &config,
        &["pkgA".to_string(), "pkgB".to_string()],
        &empty_patterns(),
    )
    .unwrap();

    // bin should be a real dir (unfolded), with foo and bar as symlinks
    let bin = target_dir.join("bin");
    assert!(
        bin.is_dir() && !is_symlink(&bin),
        "bin should be a real dir after unfolding"
    );
    assert!(is_symlink(&bin.join("foo")), "foo should be a symlink");
    assert!(is_symlink(&bin.join("bar")), "bar should be a symlink");
}

/// Paths of everything under `dir`, without following links.
fn list_tree(dir: &Path) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && !is_symlink(&path) {
            paths.extend(list_tree(&path));
        }
        paths.insert(path);
    }
    paths
}

#[test]
fn test_unfolding_nested_directories() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/a/b/c/one"), "one");
    write_file(&stow_dir.join("pkgA/a/b/only_a/file"), "only a");
    write_file(&stow_dir.join("pkgB/a/b/c/two"), "two");
    write_file(&stow_dir.join("pkgB/a/b/only_b/file"), "only b");
    let stow_tree = list_tree(&stow_dir);

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    assert_eq!(list_tree(&stow_dir), stow_tree);
    let read = |path: &str| fs::read_to_string(target_dir.join(path)).unwrap();
    assert_eq!(read("a/b/c/one"), "one");
    assert_eq!(read("a/b/c/two"), "two");
    assert!(is_symlink(&target_dir.join("a/b/only_a")));
    assert!(is_symlink(&target_dir.join("a/b/only_b")));

    // Stowing again finds everything in place, and unstowing removes it all.
    let target_tree = list_tree(&target_dir);
    run(&config, &packages, &empty_patterns()).unwrap();
    assert_eq!(list_tree(&target_dir), target_tree);

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &packages, &empty_patterns()).unwrap();
    assert!(list_tree(&target_dir).is_empty());
    assert_eq!(list_tree(&stow_dir), stow_tree);
}

/// The directory to unfold in the target is a link in the first package too,
/// which must stay as it is.
#[cfg(unix)]
#[test]
fn test_unfolding_keeps_directory_link_in_package() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("shared/d/one"), "one");
    write_file(&stow_dir.join("pkgA/a/b/other"), "other");
    let link_a = stow_dir.join("pkgA/a/b/d");
    let link_target = Path::new("../../../shared/d");
    std::os::unix::fs::symlink(link_target, &link_a).unwrap();
    write_file(&stow_dir.join("pkgB/a/b/d/two"), "two");
    let stow_tree = list_tree(&stow_dir);

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    assert_eq!(fs::read_link(&link_a).unwrap(), link_target);
    assert_eq!(list_tree(&stow_dir), stow_tree);
    let read = |path: &str| fs::read_to_string(target_dir.join(path)).unwrap();
    assert_eq!(read("a/b/d/one"), "one");
    assert_eq!(read("a/b/d/two"), "two");
}

#[test]
fn test_idempotent_restow() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/file.txt"), "content");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    // Stow again — should not error
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    let link = target_dir.join("file.txt");
    assert!(is_symlink(&link));
}

#[test]
fn test_dry_run_no_changes() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/file.txt"), "content");

    let config = Config {
        stow_dir: stow_dir.clone(),
        target_dir: target_dir.clone(),
        operation: Operation::Stow,
        dry_run: true,
        adopt: false,
        verbose: 0,
    };
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    // Nothing should have been created
    assert!(!target_dir.join("file.txt").exists());
}

/// Stow `packages` with a dry run and then for real, and return the actions that
/// each printed.
fn dry_and_real_actions(stow_dir: &Path, target_dir: &Path, packages: &[&str]) -> [Vec<String>; 2] {
    let run_bestow = |flag: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_bestow"))
            .arg("-d")
            .arg(stow_dir)
            .arg("-t")
            .arg(target_dir)
            .arg(flag)
            .args(packages)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    };
    let actions = |output: Vec<u8>, prefix: &str| {
        let output = String::from_utf8(output).unwrap();
        let lines = output.lines();
        lines
            .map(|line| line.strip_prefix(prefix).unwrap().to_string())
            .collect()
    };

    let dry = actions(run_bestow("-n").stdout, "[dry-run] ");
    let real = actions(run_bestow("-v").stderr, "[bestow] ");
    [dry, real]
}

#[test]
fn test_dry_run_plans_shared_directories_as_stowed() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/bin/one"), "one");
    write_file(&stow_dir.join("pkgA/a/b/one"), "one");
    write_file(&stow_dir.join("pkgB/bin/two"), "two");
    write_file(&stow_dir.join("pkgB/a/b/two"), "two");
    write_file(&stow_dir.join("pkgC/bin/three"), "three");
    write_file(&stow_dir.join("pkgC/a/b/three"), "three");

    let [dry, real] = dry_and_real_actions(&stow_dir, &target_dir, &["pkgA", "pkgB", "pkgC"]);

    assert!(!real.is_empty());
    assert_eq!(dry, real);
}

/// The first package's directory is folded in the target before the run.
#[test]
fn test_dry_run_plans_already_folded_directory_as_stowed() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/a/b/one"), "one");
    write_file(&stow_dir.join("pkgB/a/two"), "two");
    write_file(&stow_dir.join("pkgC/a/b/three"), "three");
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    let [dry, real] = dry_and_real_actions(&stow_dir, &target_dir, &["pkgB", "pkgC"]);

    assert!(!real.is_empty());
    assert_eq!(dry, real);
}

#[test]
fn test_dry_run_reports_conflict_between_packages() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/bin/tool"), "a");
    write_file(&stow_dir.join("pkgB/bin/tool"), "b");

    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    config.dry_run = true;
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    let error = run(&config, &packages, &empty_patterns()).unwrap_err();

    assert!(matches!(error, StowError::Conflicts(_)), "{error}");
    assert!(list_tree(&target_dir).is_empty());
}

/// A link that leads out of the stow directory only counts as a package's while
/// its directory is being unfolded, not for the packages after that.
#[cfg(unix)]
#[test]
fn test_dry_run_reports_foreign_link_in_unfolded_directory() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    let outside = tmp.path().join("outside");
    write_file(&outside, "outside");
    write_file(&stow_dir.join("pkgA/bin/one"), "one");
    std::os::unix::fs::symlink(&outside, stow_dir.join("pkgA/bin/tool")).unwrap();
    write_file(&stow_dir.join("pkgB/bin/two"), "two");
    write_file(&stow_dir.join("pkgC/bin/tool"), "tool");

    let patterns = Patterns::new(&[], &[], &["tool".to_string()]).unwrap();
    let packages = ["pkgA", "pkgB", "pkgC"].map(String::from);
    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    for dry_run in [true, false] {
        config.dry_run = dry_run;
        let error = run(&config, &packages, &patterns).unwrap_err();
        assert!(matches!(error, StowError::Conflicts(_)), "{error}");
    }
}

#[test]
fn test_ignore_pattern() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/keep.txt"), "keep");
    write_file(&stow_dir.join("pkg/skip.log"), "skip");

    let patterns = Patterns::new(&["log$".to_string()], &[], &[]).unwrap();
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &patterns).unwrap();

    assert!(is_symlink(&target_dir.join("keep.txt")));
    assert!(!target_dir.join("skip.log").exists());
}

/// The tests do not run from the target directory, so this also checks that the
/// link's relative target is not looked up from the working directory.
#[cfg(windows)]
#[test]
fn test_folded_directory_is_directory_symlink() {
    use std::os::windows::fs::FileTypeExt;

    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/confdir/sub/one"), "one");
    write_file(&stow_dir.join("pkgA/file"), "file");
    write_file(&stow_dir.join("pkgB/confdir/two"), "two");
    let file_type = |path: &str| {
        let metadata = target_dir.join(path).symlink_metadata().unwrap();
        metadata.file_type()
    };

    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    assert!(file_type("confdir").is_symlink_dir());
    assert!(file_type("file").is_symlink_file());
    let one = target_dir.join("confdir/sub/one");
    assert_eq!(fs::read_to_string(&one).unwrap(), "one");

    // Unfolding replaces the link to the directory.
    run(&config, &["pkgB".to_string()], &empty_patterns()).unwrap();

    assert!(file_type("confdir").is_dir());
    assert!(file_type("confdir/sub").is_symlink_dir());
    assert!(file_type("confdir/two").is_symlink_file());
    assert_eq!(fs::read_to_string(&one).unwrap(), "one");

    config.operation = Operation::Unstow;
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    assert_eq!(list_tree(&target_dir), BTreeSet::new());
    assert!(stow_dir.join("pkgA/confdir/sub/one").exists());
}
