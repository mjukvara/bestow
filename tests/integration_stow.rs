use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;

use tempfile::TempDir;

use bestow::{Config, Operation, StowError, ignore::Patterns, run, symlink::create_symlink};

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

/// A directory that is a symlink in its package cannot be merged with another
/// package's: stowing again would conflict, and unstowing would leave links.
#[test]
fn test_directory_link_in_package_is_not_unfolded() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("shared/d/one"), "one");
    write_file(&stow_dir.join("pkgA/a/b/other"), "other");
    let link_target: PathBuf = ["..", "..", "..", "shared", "d"].iter().collect();
    create_symlink(&link_target, &stow_dir.join("pkgA/a/b/d")).unwrap();
    write_file(&stow_dir.join("pkgB/a/b/d/two"), "two");
    let stow_tree = list_tree(&stow_dir);

    let stow = make_config(&stow_dir, &target_dir, Operation::Stow);
    let unstow = make_config(&stow_dir, &target_dir, Operation::Unstow);
    let [pkg_a, pkg_b] = ["pkgA", "pkgB"].map(String::from);
    let assert_conflict = |packages: &[String]| {
        let before = list_tree(&target_dir);
        let result = run(&stow, packages, &empty_patterns());
        assert!(
            matches!(result, Err(StowError::Conflicts(_))),
            "{packages:?}: {result:?}"
        );
        assert_eq!(list_tree(&target_dir), before, "{packages:?}");
    };

    assert_conflict(&[pkg_a.clone(), pkg_b.clone()]);
    assert_conflict(&[pkg_b.clone(), pkg_a.clone()]);

    // Also when the package with the symlink is already stowed, which it can
    // still be again, and unstowed.
    for _ in 0..2 {
        run(&stow, slice::from_ref(&pkg_a), &empty_patterns()).unwrap();
        assert_eq!(
            fs::read_to_string(target_dir.join("a/b/d/one")).unwrap(),
            "one"
        );
        assert_conflict(slice::from_ref(&pkg_b));
    }
    run(&unstow, &[pkg_a], &empty_patterns()).unwrap();
    assert!(list_tree(&target_dir).is_empty());
    assert_eq!(list_tree(&stow_dir), stow_tree);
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

/// Run bestow with `args` as a dry run and then for real, and return the actions
/// that each printed.
fn dry_and_real_actions(stow_dir: &Path, target_dir: &Path, args: &[&str]) -> [Vec<String>; 2] {
    let run_bestow = |flag: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_bestow"))
            .arg("-d")
            .arg(stow_dir)
            .arg("-t")
            .arg(target_dir)
            .arg(flag)
            .args(args)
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

#[test]
fn test_dry_run_unfolds_directory_with_ignored_files() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgA/a/one~"), "one");
    write_file(&stow_dir.join("pkgA/a/b/one~"), "one");
    write_file(&stow_dir.join("pkgB/a/two"), "two");
    write_file(&stow_dir.join("pkgB/a/b/two~"), "two");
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

/// A link in a package belongs to it wherever it leads, also after its directory
/// was unfolded.
#[cfg(unix)]
#[test]
fn test_override_replaces_link_leading_out_of_stow_dir() {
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

    let args = ["--override", "tool", "pkgA", "pkgB", "pkgC"];
    let [planned, executed] = dry_and_real_actions(&stow_dir, &target_dir, &args);

    assert_eq!(planned, executed);
    let tool = fs::read_to_string(target_dir.join("bin/tool")).unwrap();
    assert_eq!(tool, "tool");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "outside");
}

/// Links in a package may lead out of the stow directory, or nowhere.
#[cfg(unix)]
#[test]
fn test_stow_twice_and_unstow_package_with_outside_links() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&tmp.path().join("outside/file"), "outside");
    let package_dir = stow_dir.join("pkg");
    fs::create_dir_all(&package_dir).unwrap();
    for (name, to) in [
        ("file", "../../outside/file"),
        ("dir", "../../outside"),
        ("dangling", "../../missing"),
    ] {
        std::os::unix::fs::symlink(to, package_dir.join(name)).unwrap();
    }
    let packages = ["pkg".to_string()];
    let run_operation = |operation| {
        let config = make_config(&stow_dir, &target_dir, operation);
        run(&config, &packages, &empty_patterns()).unwrap();
        list_links(&target_dir)
    };

    let links = run_operation(Operation::Stow);
    assert_eq!(links.len(), 3);
    for (path, to) in &links {
        let name = path.file_name().unwrap();
        assert_eq!(to, &Path::new("../stow/pkg").join(name));
    }

    assert_eq!(run_operation(Operation::Stow), links);
    assert_eq!(run_operation(Operation::Restow), links);
    assert_eq!(run_operation(Operation::Unstow), []);
    assert!(tmp.path().join("outside/file").exists());
}

/// Links used to be made to what a link in a package resolves to.
#[cfg(unix)]
#[test]
fn test_links_to_resolved_path_in_stow_dir_are_recognised() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("shared/real"), "real");
    fs::create_dir_all(stow_dir.join("pkg")).unwrap();
    std::os::unix::fs::symlink("../shared/real", stow_dir.join("pkg/link")).unwrap();
    std::os::unix::fs::symlink("../stow/shared/real", target_dir.join("link")).unwrap();
    let links = list_links(&target_dir);
    let packages = ["pkg".to_string()];

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &packages, &empty_patterns()).unwrap();
    assert_eq!(list_links(&target_dir), links);

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &packages, &empty_patterns()).unwrap();
    assert_eq!(list_links(&target_dir), []);
}

/// A link that names a symlink in one package is not the other package's, even
/// if that symlink leads to its file.
#[cfg(unix)]
#[test]
fn test_unstow_keeps_link_to_symlink_in_other_package() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkgB/file"), "file");
    fs::create_dir_all(stow_dir.join("pkgA")).unwrap();
    std::os::unix::fs::symlink("../pkgB/file", stow_dir.join("pkgA/file")).unwrap();
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();
    let links = list_links(&target_dir);
    assert_eq!(links.len(), 1);

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkgB".to_string()], &empty_patterns()).unwrap();
    assert_eq!(list_links(&target_dir), links);

    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();
    assert_eq!(list_links(&target_dir), []);
}

/// The other package's directory is not in the stow directory, so nothing in it
/// can be linked as that package's.
#[cfg(unix)]
#[test]
fn test_link_to_outside_directory_is_not_unfolded() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&tmp.path().join("outside/one"), "one");
    fs::create_dir_all(stow_dir.join("pkgA")).unwrap();
    std::os::unix::fs::symlink("../../outside", stow_dir.join("pkgA/dir")).unwrap();
    write_file(&stow_dir.join("pkgB/dir/two"), "two");
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();
    let links = list_links(&target_dir);

    let error = run(&config, &["pkgB".to_string()], &empty_patterns()).unwrap_err();

    assert!(matches!(error, StowError::Conflicts(_)), "{error}");
    assert_eq!(list_links(&target_dir), links);
}

/// Once stowed, a directory of a package that a nested path names, and that is
/// a symlink out of the stow directory, leads outside too. That conflict has to
/// be found before the first package is stowed.
#[cfg(unix)]
#[test]
fn test_nested_package_leading_outside_is_not_unfolded() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&tmp.path().join("outside/dir/one"), "one");
    fs::create_dir_all(stow_dir.join("nested")).unwrap();
    std::os::unix::fs::symlink("../../outside", stow_dir.join("nested/pkgA")).unwrap();
    write_file(&stow_dir.join("pkgB/dir/two"), "two");
    let packages = ["nested/pkgA".to_string(), "pkgB".to_string()];
    let assert_conflict = |operation| {
        let links = list_links(&target_dir);
        let config = make_config(&stow_dir, &target_dir, operation);
        let error = run(&config, &packages, &empty_patterns()).unwrap_err();
        assert!(matches!(error, StowError::Conflicts(_)), "{error}");
        assert_eq!(list_links(&target_dir), links);
    };

    assert_conflict(Operation::Stow);

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &packages[1..], &empty_patterns()).unwrap();
    assert_conflict(Operation::Restow);
}

/// Leading to the same file outside the stow directory does not make one
/// package's link the other's.
#[cfg(unix)]
#[test]
fn test_packages_with_links_to_same_outside_file_conflict() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&tmp.path().join("outside"), "outside");
    for package in ["pkgA", "pkgB"] {
        fs::create_dir_all(stow_dir.join(package)).unwrap();
        std::os::unix::fs::symlink("../../outside", stow_dir.join(package).join("file")).unwrap();
    }
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();
    let links = list_links(&target_dir);

    let error = run(&config, &["pkgB".to_string()], &empty_patterns()).unwrap_err();
    assert!(matches!(error, StowError::Conflicts(_)), "{error}");

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkgB".to_string()], &empty_patterns()).unwrap();
    assert_eq!(list_links(&target_dir), links);
}

/// The links under `dir`, with what each points to.
fn list_links(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let paths = list_tree(dir).into_iter();
    paths
        .filter_map(|path| fs::read_link(&path).ok().map(|to| (path, to)))
        .collect()
}

/// The first package is stowed without a conflict of its own, and unfolds a
/// directory of one stowed before.
#[test]
fn test_stow_with_conflict_in_later_package_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    write_file(&stow_dir.join("stowed/dir/a"), "a");
    write_file(&stow_dir.join("pkgA/dir/b"), "b");
    write_file(&stow_dir.join("pkgA/file"), "file");
    write_file(&stow_dir.join("pkgB/new"), "package");
    write_file(&target_dir.join("new"), "target");
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["stowed".to_string()], &empty_patterns()).unwrap();
    let tree = list_tree(&target_dir);
    let links = list_links(&target_dir);
    assert_eq!(links.len(), 1);

    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    let error = run(&config, &packages, &empty_patterns()).unwrap_err();

    assert!(matches!(error, StowError::Conflicts(_)), "{error}");
    assert_eq!(list_tree(&target_dir), tree);
    assert_eq!(list_links(&target_dir), links);
    let new = fs::read_to_string(target_dir.join("new")).unwrap();
    assert_eq!(new, "target");
}

#[test]
fn test_stow_with_missing_later_package_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    write_file(&stow_dir.join("pkg/file"), "file");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    let packages = ["pkg".to_string(), "missing".to_string()];
    let error = run(&config, &packages, &empty_patterns()).unwrap_err();

    assert!(matches!(error, StowError::PackageNotFound(_)), "{error}");
    assert!(list_tree(&target_dir).is_empty());
}

#[test]
fn test_restow_with_conflict_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(target_dir.join("dir")).unwrap();
    write_file(&stow_dir.join("pkgA/a"), "a");
    write_file(&stow_dir.join("pkgA/dir/a"), "a");
    write_file(&stow_dir.join("pkgB/b"), "b");
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &packages, &empty_patterns()).unwrap();

    write_file(&stow_dir.join("pkgB/new"), "package");
    write_file(&target_dir.join("new"), "target");
    let tree = list_tree(&target_dir);
    let links = list_links(&target_dir);
    assert_eq!(links.len(), 3);

    config.operation = Operation::Restow;
    let error = run(&config, &packages, &empty_patterns()).unwrap_err();

    assert!(matches!(error, StowError::Conflicts(_)), "{error}");
    assert_eq!(list_tree(&target_dir), tree);
    assert_eq!(list_links(&target_dir), links);
    let new = fs::read_to_string(target_dir.join("new")).unwrap();
    assert_eq!(new, "target");
}

/// Unstowing empties the shared directories, so they are folded and unfolded
/// again. `kept` holds a file of the user's, and is not.
#[test]
fn test_restow_shared_directories() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    write_file(&target_dir.join("kept/file"), "file");
    for (package, file) in [("pkgA", "one"), ("pkgB", "two")] {
        for dir in ["a/b", "a/c", "kept"] {
            write_file(&stow_dir.join(package).join(dir).join(file), file);
        }
    }
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();
    let tree = list_tree(&target_dir);
    let links = list_links(&target_dir);

    let [dry, real] = dry_and_real_actions(&stow_dir, &target_dir, &["-R", "pkgA", "pkgB"]);

    assert_eq!(dry, real);
    let count = |action: &str| dry.iter().filter(|a| a.starts_with(action)).count();
    assert_eq!(count("remove symlink "), links.len());
    assert_eq!(count("rmdir "), 3);
    assert!(count("symlink ") > 0);
    assert_eq!(list_tree(&target_dir), tree);
    assert_eq!(list_links(&target_dir), links);
}

/// A directory that the restow empties is folded, as when stowing afresh.
#[test]
fn test_restow_folds_emptied_directory() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(target_dir.join("a/b")).unwrap();
    write_file(&stow_dir.join("pkg/a/b/file"), "file");
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    assert!(is_symlink(&target_dir.join("a/b/file")));

    let [dry, real] = dry_and_real_actions(&stow_dir, &target_dir, &["-R", "pkg"]);

    assert_eq!(dry, real);
    assert!(is_symlink(&target_dir.join("a")));
    let file = fs::read_to_string(target_dir.join("a/b/file")).unwrap();
    assert_eq!(file, "file");
}

/// Stow or restow two packages with a directory whose name differs only in case,
/// where the filesystem ignores case, with only `stowed` stowed before.
fn check_directories_differing_in_case(operation: Operation, stowed: &[String]) {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(target_dir.join("Bin")).unwrap();
    if !target_dir.join("bin").exists() {
        // The filesystem tells the two apart.
        return;
    }
    write_file(&stow_dir.join("pkgA/Bin/one"), "one");
    write_file(&stow_dir.join("pkgB/bin/two"), "two");
    let packages_tree = list_tree(&stow_dir);
    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, stowed, &empty_patterns()).unwrap();
    if stowed.is_empty() {
        fs::remove_dir(target_dir.join("Bin")).unwrap();
    }

    config.operation = operation;
    let packages = ["pkgA".to_string(), "pkgB".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    assert_eq!(list_tree(&stow_dir), packages_tree);
    for file in ["one", "two"] {
        let path = target_dir.join("bin").join(file);
        assert!(is_symlink(&path));
        assert_eq!(fs::read_to_string(&path).unwrap(), file);
    }
}

#[test]
fn test_stow_directories_differing_in_case() {
    check_directories_differing_in_case(Operation::Stow, &["pkgA".to_string()]);
}

#[test]
fn test_stow_unstowed_directories_differing_in_case() {
    check_directories_differing_in_case(Operation::Stow, &[]);
}

#[test]
fn test_restow_directories_differing_in_case() {
    check_directories_differing_in_case(Operation::Restow, &["pkgA".to_string()]);
}

#[test]
fn test_restow_unstowed_directories_differing_in_case() {
    check_directories_differing_in_case(Operation::Restow, &[]);
}

/// Stow into `target_dir`, which does not exist yet, then stow again and unstow.
fn check_new_target_directory(stow_dir: &Path, target_dir: &Path) {
    write_file(&stow_dir.join("pkg/.vimrc"), "vimrc");
    write_file(&stow_dir.join("pkg/dir/file"), "file");
    let run_operation = |op| {
        let config = make_config(stow_dir, target_dir, op);
        run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    };

    run_operation(Operation::Stow);

    let read = |path: &str| fs::read_to_string(target_dir.join(path)).unwrap();
    assert_eq!(read(".vimrc"), "vimrc");
    assert_eq!(read("dir/file"), "file");

    let links = list_links(target_dir);
    run_operation(Operation::Stow);
    assert_eq!(list_links(target_dir), links);

    run_operation(Operation::Unstow);
    assert_eq!(list_tree(target_dir), BTreeSet::new());
}

#[test]
fn test_new_target_directory_below_symlink() {
    let tmp = TempDir::new().unwrap();
    let link = tmp.path().join("link");
    // Windows does not follow links with `/` in them.
    let real: PathBuf = ["real", "deep", "er"].iter().collect();
    fs::create_dir_all(tmp.path().join(&real)).unwrap();
    create_symlink(&real, &link).unwrap();

    check_new_target_directory(&tmp.path().join("stow"), &link.join("new"));
}

#[test]
fn test_new_target_directory_with_parent_component() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir(tmp.path().join("dir")).unwrap();

    check_new_target_directory(&tmp.path().join("stow"), &tmp.path().join("dir/../new"));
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

#[test]
fn test_ignore_matches_path_in_package() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    // Real directories, so that what is in them is linked one by one
    for dir in ["bin", "lib", ".config/app"] {
        fs::create_dir_all(target_dir.join(dir)).unwrap();
    }
    let ignored = ["bin/tool", ".config/app/secret"];
    let stowed = ["bin/other", "lib/tool", ".config/app/settings", "secret"];
    for file in ignored.iter().chain(&stowed) {
        write_file(&stow_dir.join("pkg").join(file), "content");
    }

    let args = [
        "--ignore",
        "^bin/tool$",
        "--ignore",
        r"\.config/app/secret",
        "pkg",
    ];
    let [dry, real] = dry_and_real_actions(&stow_dir, &target_dir, &args);

    assert_eq!(dry, real);
    for file in ignored {
        assert!(!is_symlink(&target_dir.join(file)), "{file} is linked");
    }
    for file in stowed {
        assert!(is_symlink(&target_dir.join(file)), "{file} is not linked");
    }
}

/// The built-in pattern for Emacs' autosave files, `^#.*#$`, matches this path but
/// not the name of the file or of its directory.
#[test]
fn test_builtin_ignore_patterns_do_not_match_paths() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(target_dir.join("#dir")).unwrap();
    write_file(&stow_dir.join("pkg/#dir/file#"), "content");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(is_symlink(&target_dir.join("#dir/file#")));
}

#[test]
fn test_files_about_package_are_not_stowed() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    // A real directory, so that what is in it is linked one by one
    fs::create_dir_all(target_dir.join("dir")).unwrap();
    write_file(&target_dir.join("README.md"), "the user's own");

    let skipped = ["README.md", "LICENSE-MIT", "COPYING", ".gitignore"];
    let stowed = [
        "COPYING.txt",
        "MY-README",
        "dir/README.md",
        "dir/.gitignore",
    ];
    for file in skipped.iter().chain(&stowed) {
        write_file(&stow_dir.join("p").join(file), "p");
    }
    // Two packages with a README do not conflict
    write_file(&stow_dir.join("q/README.md"), "q");

    let mut config = make_config(&stow_dir, &target_dir, Operation::Stow);
    config.adopt = true;
    let packages = ["p".to_string(), "q".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    for file in skipped {
        assert!(!is_symlink(&target_dir.join(file)), "{file} is linked");
    }
    for file in stowed {
        assert!(is_symlink(&target_dir.join(file)), "{file} is not linked");
    }
    let own = fs::read_to_string(target_dir.join("README.md")).unwrap();
    assert_eq!(own, "the user's own");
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
