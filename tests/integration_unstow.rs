use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use bestow::{Config, Operation, ignore::Patterns, run, symlink::create_symlink};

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

fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

#[test]
fn test_basic_unstow() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/file.txt"), "content");

    // Stow first
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    assert!(is_symlink(&target_dir.join("file.txt")));

    // Unstow
    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    assert!(!target_dir.join("file.txt").exists());
}

#[test]
fn test_unstow_cleans_empty_dirs() {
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

    // Unstow both
    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(
        &config,
        &["pkgA".to_string(), "pkgB".to_string()],
        &empty_patterns(),
    )
    .unwrap();

    // bin dir should be cleaned up
    assert!(
        !target_dir.join("bin").exists(),
        "empty bin dir should be removed"
    );
}

#[test]
fn test_restow_after_adding_file() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkg/bin/original"), "orig");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    // Add a new file to the package
    write_file(&stow_dir.join("pkg/bin/new_file"), "new");

    // Restow
    let config = make_config(&stow_dir, &target_dir, Operation::Restow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    // The bin dir may be folded (a dir symlink) or unfolded. Either way, new_file
    // must be accessible through the target.
    let new_file_path = target_dir.join("bin/new_file");
    assert!(
        new_file_path.exists(),
        "new_file should be accessible after restow"
    );
    // If bin is a folded dir symlink, bin itself is the symlink; if unfolded,
    // each file is a symlink.
    let bin_path = target_dir.join("bin");
    assert!(
        is_symlink(&bin_path) || is_symlink(&new_file_path),
        "either bin or new_file should be a symlink"
    );
}

#[test]
fn test_unstow_only_own_package_links() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();

    write_file(&stow_dir.join("pkgA/bin/foo"), "foo");
    write_file(&stow_dir.join("pkgB/bin/bar"), "bar");

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(
        &config,
        &["pkgA".to_string(), "pkgB".to_string()],
        &empty_patterns(),
    )
    .unwrap();

    // Unstow only pkgA
    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkgA".to_string()], &empty_patterns()).unwrap();

    // pkgA's file should be gone; pkgB's should remain
    assert!(!target_dir.join("bin/foo").exists());
    assert!(is_symlink(&target_dir.join("bin/bar")));
}

#[test]
fn test_unstow_keeps_unrelated_empty_dirs() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    write_file(&stow_dir.join("pkg/config/app/file"), "content");

    // `config/app` exists, so the package is linked file by file
    fs::create_dir_all(target_dir.join("config/app")).unwrap();
    let unrelated = [
        target_dir.join("Downloads/empty"),
        target_dir.join("config/other"),
    ];
    for dir in &unrelated {
        fs::create_dir_all(dir).unwrap();
    }

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    assert!(is_symlink(&target_dir.join("config/app/file")));

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(!target_dir.join("config/app").exists());
    for dir in &unrelated {
        assert!(dir.is_dir(), "{} should be kept", dir.display());
    }
}

#[test]
fn test_unstow_removes_emptied_parents() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    write_file(&stow_dir.join("pkg/a/b/one"), "one");
    write_file(&stow_dir.join("pkg/a/c/two"), "two");
    fs::create_dir_all(target_dir.join("a/b")).unwrap();
    fs::create_dir_all(target_dir.join("a/c")).unwrap();

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();
    assert!(is_symlink(&target_dir.join("a/b/one")));
    assert!(is_symlink(&target_dir.join("a/c/two")));

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    assert!(!target_dir.join("a").exists());
    assert!(target_dir.is_dir(), "the target itself should be kept");
}

#[cfg(unix)]
#[test]
fn test_unstow_ignores_unreadable_sibling_dir() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    write_file(&stow_dir.join("pkg/file"), "content");
    let unreadable = target_dir.join("unreadable");
    fs::create_dir_all(&unreadable).unwrap();

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &["pkg".to_string()], &empty_patterns()).unwrap();

    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    let result = run(&config, &["pkg".to_string()], &empty_patterns());
    // Restored before any assertion, so that `TempDir` can clean up
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755)).unwrap();

    result.unwrap();
    assert!(!is_symlink(&target_dir.join("file")));
    assert!(unreadable.is_dir());
}

/// Stow the packages `p` and `q`, whose files are given, one after the other, and
/// return the links in the target. Check that unstowing both leaves nothing.
fn stow_and_unstow_both(files: &[&str], patterns: &Patterns) -> Vec<String> {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    for file in files {
        write_file(&stow_dir.join(file), "content");
    }
    let packages = ["p".to_string(), "q".to_string()];

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    for package in &packages {
        run(&config, std::slice::from_ref(package), patterns).unwrap();
    }
    let mut links = Vec::new();
    list_links(&target_dir, "", &mut links);
    links.sort();

    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &packages, patterns).unwrap();
    let left: Vec<_> = fs::read_dir(&target_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "left in the target: {left:?}");

    links
}

/// Add the links below `dir` to `links`, as paths starting with `prefix`.
fn list_links(dir: &Path, prefix: &str, links: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
        if is_symlink(&entry.path()) {
            links.push(name);
        } else {
            list_links(&entry.path(), &format!("{name}/"), links);
        }
    }
}

#[test]
fn test_unfolding_skips_ignored_files() {
    let files = [
        "p/d/a",
        "p/d/a~",
        "p/d/x.orig",
        "p/d/.git/config",
        "p/d/README",
        "q/d/b",
    ];
    let patterns = Patterns::new(&["^README$".to_string()], &[], &[]).unwrap();

    let links = stow_and_unstow_both(&files, &patterns);

    assert_eq!(links, ["d/a", "d/b"]);
}

#[test]
fn test_unfolding_skips_ignored_paths() {
    let files = ["p/d/a", "p/d/x", "p/d/e/x", "p/x", "q/d/b", "q/d/e/c"];
    let patterns = Patterns::new(&["^d/x$".to_string()], &[], &[]).unwrap();

    let links = stow_and_unstow_both(&files, &patterns);

    assert_eq!(links, ["d/a", "d/b", "d/e/c", "d/e/x", "x"]);
}

#[test]
fn test_directories_with_only_ignored_paths_stay_folded() {
    let files = ["p/d/e/a", "q/d/e/b"];
    let patterns = Patterns::new(&["^d/e/b$".to_string()], &[], &[]).unwrap();

    let links = stow_and_unstow_both(&files, &patterns);

    assert_eq!(links, ["d/e"]);
}

/// Neither the link to a file that is still in the package nor the one to a file
/// that is gone is removed.
#[test]
fn test_unstow_keeps_links_at_ignored_paths() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    for dir in ["bin", "lib"] {
        fs::create_dir_all(target_dir.join(dir)).unwrap();
        for file in ["file", "gone"] {
            write_file(&stow_dir.join("p").join(dir).join(file), "content");
        }
    }
    let packages = ["p".to_string()];
    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    run(&config, &packages, &empty_patterns()).unwrap();
    for dir in ["bin", "lib"] {
        fs::remove_file(stow_dir.join("p").join(dir).join("gone")).unwrap();
    }

    let patterns = Patterns::new(&["^bin/(file|gone)$".to_string()], &[], &[]).unwrap();
    let config = make_config(&stow_dir, &target_dir, Operation::Unstow);
    run(&config, &packages, &patterns).unwrap();

    let mut links = Vec::new();
    list_links(&target_dir, "", &mut links);
    links.sort();
    assert_eq!(links, ["bin/file", "bin/gone"]);
}

/// Unfolding `d/e` would leave an empty directory there.
#[test]
fn test_directories_with_only_ignored_files_stay_folded() {
    let files = ["p/d/e/a~", "q/d/e/b~"];

    let links = stow_and_unstow_both(&files, &empty_patterns());

    assert_eq!(links, ["d/e"]);
}

/// Stow a package, remove some of its files, and run `op` on it. Return the
/// links that are then in the target.
fn links_after_removing_files(op: Operation) -> Vec<String> {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    for file in ["p/a", "p/b", "p/d/a", "p/d/b", "p/folded/a", "q/b2"] {
        write_file(&stow_dir.join(file), "content");
    }
    // `d` has something else in it, so it is never folded
    fs::create_dir_all(target_dir.join("d/other")).unwrap();

    let config = make_config(&stow_dir, &target_dir, Operation::Stow);
    let packages = ["p".to_string(), "q".to_string()];
    run(&config, &packages, &empty_patterns()).unwrap();

    for file in ["p/b", "p/d/b", "q/b2"] {
        fs::remove_file(stow_dir.join(file)).unwrap();
    }
    fs::remove_dir_all(stow_dir.join("p/folded")).unwrap();

    let config = make_config(&stow_dir, &target_dir, op);
    run(&config, &packages[..1], &empty_patterns()).unwrap();

    let mut links = Vec::new();
    list_links(&target_dir, "", &mut links);
    links.sort();
    links
}

#[test]
fn test_unstow_removes_links_to_files_gone_from_package() {
    // The link into `q` is not this package's
    assert_eq!(links_after_removing_files(Operation::Unstow), ["b2"]);
}

#[test]
fn test_restow_removes_links_to_files_gone_from_package() {
    assert_eq!(
        links_after_removing_files(Operation::Restow),
        ["a", "b2", "d/a"]
    );
}

#[test]
fn test_links_in_directories_gone_from_package_are_removed() {
    for (op, expected) in [
        (Operation::Unstow, &[][..]),
        (Operation::Restow, &["file", "replaced"][..]),
    ] {
        let tmp = TempDir::new().unwrap();
        let stow_dir = tmp.path().join("stow");
        let target_dir = tmp.path().join("target");
        let package = stow_dir.join("p");
        for file in ["file", "gone/a", "gone/sub/b", "replaced/c"] {
            write_file(&package.join(file), "content");
        }
        // These exist, so the files in them are linked one by one
        for dir in ["gone/sub", "replaced"] {
            fs::create_dir_all(target_dir.join(dir)).unwrap();
        }
        run_operation(&stow_dir, &target_dir, Operation::Stow, &["p"]);
        assert_eq!(
            sorted_links(&target_dir),
            ["file", "gone/a", "gone/sub/b", "replaced/c"]
        );

        for dir in ["gone", "replaced"] {
            fs::remove_dir_all(package.join(dir)).unwrap();
        }
        write_file(&package.join("replaced"), "now a file");
        run_operation(&stow_dir, &target_dir, op, &["p"]);

        assert_eq!(sorted_links(&target_dir), expected);
        assert_eq!(fs::read_dir(&target_dir).unwrap().count(), expected.len());
    }
}

#[cfg(unix)]
#[test]
fn test_unstow_keeps_links_in_directories_not_in_package() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    // The target contains the stow directory
    let target_dir = tmp.path();
    let stow_dir = target_dir.join("stow");
    write_file(&stow_dir.join("p/file"), "content");

    let links = [
        ("dir/outside", "gone"),
        ("dir/similar-name", "../stow/p2/gone"),
        ("dir/not-gone", "../stow/p/file"),
        ("ignored~/link", "../stow/p/gone"),
        ("stow/link", "p/gone"),
        // Nothing in `unrelated` is the package's, so it is not searched further
        ("unrelated/dir/link", "../../stow/p/gone"),
    ];
    for (link, destination) in links {
        let link = target_dir.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(destination, link).unwrap();
    }

    run_operation(&stow_dir, target_dir, Operation::Unstow, &["p"]);

    for (link, _) in links {
        assert!(is_symlink(&target_dir.join(link)), "{link} should be kept");
    }
}

#[cfg(unix)]
#[test]
fn test_unstow_keeps_other_broken_links() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    // The target contains the stow directory, and the package has a directory
    // with the same path as itself
    let target_dir = tmp.path();
    write_file(&stow_dir.join("p/file"), "content");
    write_file(&stow_dir.join("p/stow/p/file"), "content");

    let links = [
        ("outside", "gone"),
        ("similar-name", "stow/p2/gone"),
        ("ignored~", "stow/p/gone"),
        ("stow/p/in-package", "gone"),
    ];
    for (link, destination) in links {
        symlink(destination, target_dir.join(link)).unwrap();
    }

    let config = make_config(&stow_dir, target_dir, Operation::Unstow);
    run(&config, &["p".to_string()], &empty_patterns()).unwrap();

    for (link, _) in links {
        assert!(is_symlink(&target_dir.join(link)), "{link} should be kept");
    }
}

/// Makes `package` in the stow directory a symlink to `repo`, which has `files`.
/// Returns the stow and target directories.
fn make_linked_package(tmp: &TempDir, package: &str, files: &[&str]) -> [PathBuf; 2] {
    // Resolved, so that links can be compared with paths in it.
    let root = fs::canonicalize(tmp.path()).unwrap();
    let [stow_dir, target_dir] = ["stow", "target"].map(|dir| root.join(dir));
    let package_dir = stow_dir.join(package);
    fs::create_dir_all(package_dir.parent().unwrap()).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    for file in files {
        write_file(&root.join("repo").join(file), file);
    }
    let to_root: PathBuf = Path::new(package).components().map(|_| "..").collect();
    create_symlink(&to_root.join("repo"), &package_dir).unwrap();
    [stow_dir, target_dir]
}

fn run_operation(stow_dir: &Path, target_dir: &Path, op: Operation, packages: &[&str]) {
    let packages: Vec<_> = packages.iter().map(|p| p.to_string()).collect();
    let config = make_config(stow_dir, target_dir, op);
    run(&config, &packages, &empty_patterns()).unwrap();
}

fn sorted_links(dir: &Path) -> Vec<String> {
    let mut links = Vec::new();
    list_links(dir, "", &mut links);
    links.sort();
    links
}

/// Paths of a package that is a symlink, directly in the stow directory or not.
const LINKED_PACKAGES: [&str; 2] = ["p", "nested/p"];

#[test]
fn test_package_that_is_symlink() {
    for package in LINKED_PACKAGES {
        let tmp = TempDir::new().unwrap();
        let [stow_dir, target_dir] = make_linked_package(&tmp, package, &["a", "gone", "bin/x"]);
        // A symlink in the package is the package's file, whatever it leads to.
        create_symlink(Path::new("a"), &tmp.path().join("repo/link")).unwrap();

        let stow = |op| run_operation(&stow_dir, &target_dir, op, &[package]);
        stow(Operation::Stow);
        let link = fs::read_link(target_dir.join("bin")).unwrap();
        assert_eq!(link, Path::new("../stow").join(package).join("bin"));

        stow(Operation::Stow);
        assert_eq!(sorted_links(&target_dir), ["a", "bin", "gone", "link"]);

        fs::remove_file(tmp.path().join("repo/gone")).unwrap();
        stow(Operation::Restow);
        assert_eq!(sorted_links(&target_dir), ["a", "bin", "link"]);

        stow(Operation::Unstow);
        assert_eq!(fs::read_dir(&target_dir).unwrap().count(), 0);
    }
}

#[test]
fn test_package_that_is_symlink_shares_directory() {
    for package in LINKED_PACKAGES {
        let tmp = TempDir::new().unwrap();
        let [stow_dir, target_dir] = make_linked_package(&tmp, package, &["bin/x"]);
        write_file(&stow_dir.join("q/bin/y"), "y");

        for packages in [[package, "q"], ["q", package]] {
            let stow = |op, packages: &[&str]| run_operation(&stow_dir, &target_dir, op, packages);
            stow(Operation::Stow, &packages);
            stow(Operation::Stow, &packages);
            let link = fs::read_link(target_dir.join("bin/x")).unwrap();
            assert_eq!(link, Path::new("../../stow").join(package).join("bin/x"));

            stow(Operation::Unstow, &[package]);
            assert_eq!(sorted_links(&target_dir), ["bin/y"]);
            stow(Operation::Unstow, &["q"]);
            assert_eq!(fs::read_dir(&target_dir).unwrap().count(), 0);
        }
    }
}

/// The package can then be named by two paths in the stow directory.
#[test]
fn test_package_that_is_symlink_below_symlink_in_stow_dir() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, target_dir] = make_linked_package(&tmp, "nested/p", &["a"]);
    create_symlink(Path::new("nested"), &stow_dir.join("alias")).unwrap();

    let stow = |op, package| run_operation(&stow_dir, &target_dir, op, &[package]);
    stow(Operation::Stow, "alias/p");
    stow(Operation::Stow, "alias/p");
    stow(Operation::Stow, "nested/p");
    assert_eq!(sorted_links(&target_dir), ["a"]);

    stow(Operation::Unstow, "alias/p");
    assert_eq!(sorted_links(&target_dir), [""; 0]);
}

/// Older versions linked straight to the directory that the package leads to.
#[test]
fn test_unstow_old_links_of_package_that_is_symlink() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, target_dir] = make_linked_package(&tmp, "p", &["a", "bin/x"]);
    let outside = tmp.path().join("outside");
    write_file(&outside, "outside");
    for name in ["link", "old-link"] {
        create_symlink(&outside, &tmp.path().join("repo").join(name)).unwrap();
    }

    for name in ["a", "bin", "gone", "old-link"] {
        create_symlink(
            &Path::new("..").join("repo").join(name),
            &target_dir.join(name),
        )
        .unwrap();
    }
    // The user's own, though it leads to the same file as the package's symlink.
    create_symlink(&outside, &target_dir.join("link")).unwrap();

    run_operation(&stow_dir, &target_dir, Operation::Unstow, &["p"]);

    assert_eq!(sorted_links(&target_dir), ["link"]);
}

/// The links in the target are then also files of the package.
#[test]
fn test_unstow_package_that_leads_to_target_keeps_links() {
    let tmp = TempDir::new().unwrap();
    let stow_dir = tmp.path().join("stow");
    let target_dir = tmp.path().join("target");
    fs::create_dir_all(&stow_dir).unwrap();
    write_file(&target_dir.join("a"), "a");
    create_symlink(Path::new("a"), &target_dir.join("link")).unwrap();
    create_symlink(Path::new("missing"), &target_dir.join("broken")).unwrap();
    create_symlink(&Path::new("..").join("target"), &stow_dir.join("p")).unwrap();

    run_operation(&stow_dir, &target_dir, Operation::Unstow, &["p"]);

    assert!(is_symlink(&target_dir.join("link")));
    assert!(is_symlink(&target_dir.join("broken")));
}

/// Older versions stowed files about the package itself.
#[test]
fn test_old_links_to_files_about_package_are_removed() {
    for (op, expected) in [
        (Operation::Unstow, &[][..]),
        (Operation::Restow, &["file"][..]),
    ] {
        let tmp = TempDir::new().unwrap();
        let stow_dir = tmp.path().join("stow");
        let target_dir = tmp.path().join("target");
        fs::create_dir_all(&target_dir).unwrap();
        for name in ["README.md", ".gitignore", "file"] {
            write_file(&stow_dir.join("p").join(name), name);
            let destination = Path::new("..").join("stow").join("p").join(name);
            create_symlink(&destination, &target_dir.join(name)).unwrap();
        }

        run_operation(&stow_dir, &target_dir, op, &["p"]);

        assert_eq!(sorted_links(&target_dir), expected);
    }
}
