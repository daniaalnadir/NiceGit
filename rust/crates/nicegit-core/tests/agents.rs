//! Integration tests for coding-agent worktrees: their task records, their progress, and how
//! the records disappear with the worktree, run against real repositories in temporary folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use nicegit_core::agents::{read_record, AgentKind, AgentTask, RECORD_FILE};
use nicegit_core::client::GitClient;
use nicegit_core::models::{Snapshot, Worktree};
use tempfile::TempDir;

// MARK: Helpers

/// Runs raw Git in `directory`, returning its output without checking the status.
fn git_output(directory: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new("git");
    command.args(arguments).current_dir(directory);
    // Inherited repository variables would redirect these commands to another repository.
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR"] {
        command.env_remove(key);
    }
    command.output().unwrap_or_else(|error| panic!("could not run git {arguments:?}: {error}"))
}

/// Runs raw Git in `directory` and returns its standard output, panicking on failure.
fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = git_output(directory, arguments);
    assert!(output.status.success(), "git {arguments:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Sets the identity and signing options in the repository's own config only.
fn configure(directory: &Path) {
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        // Keeps line endings byte-for-byte on Windows, where Git may default to autocrlf.
        ("core.autocrlf", "false"),
    ] {
        git(directory, &["config", key, value]);
    }
}

fn write_file(directory: &Path, relative: &str, contents: &[u8]) {
    let file = directory.join(relative);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).expect("create parent folder");
    }
    fs::write(file, contents).expect("write file");
}

/// Writes, stages, and commits one file in `directory`, returning the new HEAD.
fn commit_in(directory: &Path, relative: &str, contents: &[u8], message: &str) -> String {
    write_file(directory, relative, contents);
    git(directory, &["add", "--", relative]);
    git(directory, &["commit", "--quiet", "-m", message]);
    git(directory, &["rev-parse", "HEAD"]).trim().to_string()
}

/// A temporary repository on branch `main` with one commit, returned with that commit's ID.
fn repo_with_commit() -> (TempDir, String) {
    let dir = tempfile::tempdir().expect("create temp dir");
    git(dir.path(), &["init", "-b", "main"]);
    configure(dir.path());
    let base = commit_in(dir.path(), "a.txt", b"one\n", "First");
    (dir, base)
}

fn client() -> GitClient {
    GitClient::new()
}

fn snapshot(directory: &Path) -> Snapshot {
    client().load_snapshot(directory, 100).expect("load snapshot")
}

/// The linked worktree at `folder`, as Git lists it, comparing resolved locations.
fn listed_worktree(worktrees: &[Worktree], folder: &Path) -> Worktree {
    let wanted = fs::canonicalize(folder).expect("resolve worktree folder");
    worktrees
        .iter()
        .find(|worktree| fs::canonicalize(&worktree.path).map(|resolved| resolved == wanted).unwrap_or(false))
        .cloned()
        .unwrap_or_else(|| panic!("no worktree listed at {}", folder.display()))
}

fn sample_task(base_branch: &str, base_commit: &str) -> AgentTask {
    AgentTask {
        agent: AgentKind::Claude,
        task: "Fix the search box crash\n\nIt fails on \"empty\" input.".to_string(),
        base_branch: base_branch.to_string(),
        base_commit: base_commit.to_string(),
        started_at: 1_700_000_000,
    }
}

/// A parent folder for worktrees, and a destination inside it that does not exist yet.
fn destination_in(parent: &TempDir, name: &str) -> PathBuf {
    parent.path().join(name)
}

// MARK: Creating

#[test]
fn agent_worktree_records_its_task_and_shows_in_snapshots() {
    let (repo, base) = repo_with_commit();
    let parent = tempfile::tempdir().expect("create parent");
    let destination = destination_in(&parent, "agent-x");
    let task = sample_task("main", &base);

    let root = client().create_agent_worktree(&task, "agent/x", &base, &destination, repo.path()).expect("create agent worktree");

    assert_eq!(git(repo.path(), &["rev-parse", "refs/heads/agent/x"]).trim(), base);
    let admin = PathBuf::from(git(&destination, &["rev-parse", "--path-format=absolute", "--git-dir"]).trim());
    assert!(admin.join(RECORD_FILE).is_file(), "record missing at {}", admin.display());
    assert_eq!(read_record(&root), Some(task.clone()));

    let snapshot = snapshot(repo.path());
    let listed = listed_worktree(&snapshot.worktrees, &root);
    assert_eq!(listed.agent_task, Some(task.clone()));
    assert_eq!(listed.agent(), Some("Claude"));
    assert_eq!(listed.branch.as_deref(), Some("agent/x"));
    let main = listed_worktree(&snapshot.worktrees, repo.path());
    assert_eq!(main.agent_task, None);
    assert_eq!(main.agent(), None);
}

#[test]
fn agent_worktree_refuses_an_existing_branch_and_creates_nothing() {
    let (repo, base) = repo_with_commit();
    git(repo.path(), &["branch", "agent/x"]);
    let parent = tempfile::tempdir().expect("create parent");
    let destination = destination_in(&parent, "agent-x");
    let task = sample_task("main", &base);

    let error =
        client().create_agent_worktree(&task, "agent/x", &base, &destination, repo.path()).expect_err("an existing branch must be refused");

    assert!(error.to_string().contains("already exists"), "{error}");
    assert!(!destination.exists());
    assert_eq!(git(repo.path(), &["worktree", "list", "--porcelain"]).matches("worktree ").count(), 1);
}

#[test]
fn removing_the_agent_worktree_removes_its_record() {
    let (repo, base) = repo_with_commit();
    let parent = tempfile::tempdir().expect("create parent");
    let destination = destination_in(&parent, "agent-x");
    let task = sample_task("main", &base);
    let root = client().create_agent_worktree(&task, "agent/x", &base, &destination, repo.path()).expect("create agent worktree");
    let admin = PathBuf::from(git(&root, &["rev-parse", "--path-format=absolute", "--git-dir"]).trim());
    assert!(admin.join(RECORD_FILE).is_file());

    git(repo.path(), &["worktree", "remove", root.to_str().expect("utf-8 path")]);

    assert!(!admin.exists(), "admin dir survived: {}", admin.display());
    assert_eq!(read_record(&root), None);
    let snapshot = snapshot(repo.path());
    assert_eq!(snapshot.worktrees.len(), 1);
}

#[test]
fn read_record_is_none_for_the_main_worktree_and_missing_folders() {
    let (repo, _) = repo_with_commit();
    assert_eq!(read_record(repo.path()), None);
    assert_eq!(read_record(&repo.path().join("does-not-exist")), None);
}

// MARK: Progress

#[test]
fn agent_progress_counts_commits_files_and_lines_from_the_merge_base() {
    let (repo, base) = repo_with_commit();
    let parent = tempfile::tempdir().expect("create parent");
    let destination = destination_in(&parent, "agent-x");
    let task = sample_task("main", &base);
    let root = client().create_agent_worktree(&task, "agent/x", &base, &destination, repo.path()).expect("create agent worktree");

    // Commit 1 replaces a line and adds a binary file; commit 2 adds a two-line file.
    commit_in(&root, "a.txt", b"uno\n", "Translate");
    commit_in(&root, "bin.dat", b"\x00\x01binary\x02", "Add binary");
    commit_in(&root, "notes.txt", b"x\ny\n", "Add notes");

    let progress = client().agent_progress(&base, "agent/x", repo.path()).expect("progress");
    assert_eq!(progress.commits, 3);
    assert_eq!(progress.files, 3);
    assert_eq!(progress.insertions, 3);
    assert_eq!(progress.deletions, 1);

    // The base branch moves on with an unrelated commit; the merge base keeps the totals steady.
    commit_in(repo.path(), "other.txt", b"elsewhere\n", "Unrelated");
    let moved = client().agent_progress("main", "agent/x", repo.path()).expect("progress after base moved");
    assert_eq!(moved.commits, 3);
    assert_eq!(moved.files, 3);
    assert_eq!(moved.insertions, 3);
    assert_eq!(moved.deletions, 1);
}

#[test]
fn handover_and_release_context_stop_at_the_requested_commit() {
    let (repo, base) = repo_with_commit();
    let path = repo.path();
    git(path, &["tag", "v1.0"]);
    let next = commit_in(path, "b.txt", b"two\n", "Second change");
    commit_in(path, "c.txt", b"three\n", "Later work");
    for start in ["", &base] {
        let text = client().review_context(&next, Some(start), path).unwrap();
        assert!(text.contains("Second change") && text.contains("b.txt"));
        assert!(!text.contains("Later work") && !text.contains("First"));
    }
}
