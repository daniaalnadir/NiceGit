//! Writes that must never follow a symbolic link out of the repository: conflict resolution and
//! snapshot restores. Unix-only, since the tests create symbolic links.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

use nicegit_core::client::GitClient;
use nicegit_core::snapshots::{restore_from_snapshot, take_snapshot, DEFAULT_MAX_FILE_BYTES};

fn git_output(directory: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new("git");
    command.args(arguments).current_dir(directory);
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR"] {
        command.env_remove(key);
    }
    command.output().unwrap_or_else(|error| panic!("could not run git {arguments:?}: {error}"))
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = git_output(directory, arguments);
    assert!(output.status.success(), "git {arguments:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    fs::write(root.join("tracked.txt"), "base\n").unwrap();
    git(root, &["add", "--all"]);
    git(root, &["commit", "-q", "-m", "base"]);
    dir
}

/// Makes a merge conflict in `a.txt` between `main` and `side`. Leaves the repository on `main`
/// with the conflict in place.
fn conflicted_repository() -> tempfile::TempDir {
    let dir = repository();
    let root = dir.path();
    fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "--all"]);
    git(root, &["commit", "-q", "-m", "a"]);
    git(root, &["checkout", "-q", "-b", "side"]);
    fs::write(root.join("a.txt"), "side\n").unwrap();
    git(root, &["commit", "-q", "-am", "side"]);
    git(root, &["checkout", "-q", "main"]);
    fs::write(root.join("a.txt"), "main\n").unwrap();
    git(root, &["commit", "-q", "-am", "main"]);
    assert!(!git_output(root, &["merge", "--no-edit", "side"]).status.success());
    dir
}

#[test]
fn a_planted_link_named_like_the_old_temporary_file_is_left_alone() {
    let dir = conflicted_repository();
    let root = dir.path();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("victim.txt");
    fs::write(&outside_file, "untouched\n").unwrap();
    // The name the old code used for its temporary file, linked to a file outside the repository.
    let planted = root.join(format!(".a.txt.nicegit-{}.tmp", std::process::id()));
    symlink(&outside_file, &planted).unwrap();

    let client = GitClient::new();
    let document = client.load_conflict("a.txt", root).unwrap();
    client.resolve_conflict(&document, "resolved\n", root).unwrap();

    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "resolved\n");
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "untouched\n", "nothing outside the repository is written");
    assert!(planted.symlink_metadata().unwrap().file_type().is_symlink(), "the planted link is left as it was");
    assert!(!git(root, &["ls-files", "-u", "--", "a.txt"]).contains("a.txt"), "the file is staged as resolved");
}

#[test]
fn a_conflicted_file_replaced_by_a_link_is_not_written_through() {
    let dir = conflicted_repository();
    let root = dir.path();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("victim.txt");
    fs::write(&outside_file, "untouched\n").unwrap();

    let client = GitClient::new();
    let document = client.load_conflict("a.txt", root).unwrap();
    fs::remove_file(root.join("a.txt")).unwrap();
    symlink(&outside_file, root.join("a.txt")).unwrap();

    assert!(client.resolve_conflict(&document, "resolved\n", root).is_err());
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "untouched\n");
}

#[test]
fn a_snapshot_is_not_restored_through_a_linked_folder() {
    let dir = repository();
    let root = dir.path();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/keep.txt"), "saved\n").unwrap();
    let client = GitClient::new();
    let snapshot = take_snapshot(&client, root, DEFAULT_MAX_FILE_BYTES).unwrap().expect("a snapshot is taken");

    let outside = tempfile::tempdir().unwrap();
    fs::remove_dir_all(root.join("data")).unwrap();
    symlink(outside.path(), root.join("data")).unwrap();

    assert!(restore_from_snapshot(&client, &snapshot, &["data/keep.txt".to_string()], root).is_err());
    assert!(!outside.path().join("keep.txt").exists(), "nothing is written outside the repository");
}

#[test]
fn a_snapshot_link_entry_replaces_the_link_but_not_its_target() {
    let dir = repository();
    let root = dir.path();
    fs::write(root.join("target.txt"), "target\n").unwrap();
    symlink("target.txt", root.join("ln")).unwrap();
    let client = GitClient::new();
    let snapshot = take_snapshot(&client, root, DEFAULT_MAX_FILE_BYTES).unwrap().expect("a snapshot is taken");

    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("victim.txt");
    fs::write(&outside_file, "untouched\n").unwrap();
    fs::remove_file(root.join("ln")).unwrap();
    symlink(&outside_file, root.join("ln")).unwrap();

    restore_from_snapshot(&client, &snapshot, &["ln".to_string()], root).unwrap();
    assert_eq!(fs::read_link(root.join("ln")).unwrap(), Path::new("target.txt"));
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "untouched\n");
}
