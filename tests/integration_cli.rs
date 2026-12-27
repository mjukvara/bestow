//! Tests that start the command, for what `main` does with its arguments and
//! with the result.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

/// Create a stow directory with a package `pkg` that holds `file` and `other`,
/// and an empty target directory.
fn stow_and_target(tmp: &TempDir) -> [PathBuf; 2] {
    let [stow_dir, target_dir] = ["stow", "target"].map(|name| tmp.path().join(name));
    fs::create_dir_all(stow_dir.join("pkg")).unwrap();
    fs::create_dir(&target_dir).unwrap();
    for name in ["file", "other"] {
        fs::write(stow_dir.join("pkg").join(name), "package").unwrap();
    }
    [stow_dir, target_dir]
}

/// Run bestow in `stow_dir`, which is the stow directory by default.
fn bestow(stow_dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bestow"))
        .current_dir(stow_dir)
        .args(args)
        .output()
        .unwrap()
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn relative_target_gets_working_links_that_delete_removes() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, target_dir] = stow_and_target(&tmp);

    assert_success(&bestow(&stow_dir, &["-t", "../target", "pkg"]));
    assert_eq!(names(&target_dir), ["file", "other"]);
    for name in ["file", "other"] {
        let path = target_dir.join(name);
        assert!(path.is_symlink(), "{name}");
        assert_eq!(fs::read_to_string(path).unwrap(), "package", "{name}");
    }

    assert_success(&bestow(&stow_dir, &["-t", "../target", "-D", "pkg"]));
    assert!(names(&target_dir).is_empty());
    assert_eq!(names(&stow_dir.join("pkg")), ["file", "other"]);
}

#[test]
fn target_is_parent_of_stow_dir_by_default() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, _] = stow_and_target(&tmp);

    assert_success(&bestow(&stow_dir, &["pkg"]));

    assert_eq!(names(tmp.path()), ["file", "other", "stow", "target"]);
}

#[test]
fn adopt_moves_file_into_package() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, target_dir] = stow_and_target(&tmp);
    let file = target_dir.join("file");
    fs::write(&file, "target").unwrap();

    assert_success(&bestow(&stow_dir, &["-t", "../target", "--adopt", "pkg"]));

    assert!(file.is_symlink());
    let adopted = fs::read_to_string(stow_dir.join("pkg/file")).unwrap();
    assert_eq!(adopted, "target");
}

#[test]
fn conflict_exits_with_1_and_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let [stow_dir, target_dir] = stow_and_target(&tmp);
    let file = target_dir.join("file");
    fs::write(&file, "target").unwrap();

    let output = bestow(&stow_dir, &["-t", "../target", "pkg"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("conflicts detected"), "{stderr}");
    assert_eq!(names(&target_dir), ["file"]);
    assert!(!file.is_symlink());
    assert_eq!(fs::read_to_string(&file).unwrap(), "target");
}
