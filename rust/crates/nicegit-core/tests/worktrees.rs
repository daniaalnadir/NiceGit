//! Integration tests for creating, locking, moving, summarising, and force-removing linked
//! worktrees, run against real repositories in temporary folders.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use nicegit_core::client::GitClient;
use nicegit_core::models::{GitError, Snapshot, Worktree, WorktreeSummary};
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

/// A temporary repository on branch `main`.
struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        git(dir.path(), &["init", "-b", "main"]);
        configure(dir.path());
        Repo { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, arguments: &[&str]) -> String {
        git(self.path(), arguments)
    }

    fn write(&self, relative: &str, contents: &str) {
        write_file(self.path(), relative, contents);
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Writes, stages, and commits one file, returning the new HEAD.
    fn commit(&self, relative: &str, contents: &str, message: &str) -> String {
        self.write(relative, contents);
        self.git(&["add", "--", relative]);
        self.git(&["commit", "--quiet", "-m", message]);
        self.head()
    }
}

fn write_file(directory: &Path, relative: &str, contents: &str) {
    let file = directory.join(relative);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).expect("create parent folder");
    }
    fs::write(file, contents).expect("write file");
}

/// The message of an expected refusal, panicking if the call succeeded.
fn error_text<T: std::fmt::Debug>(result: Result<T, GitError>) -> String {
    match result {
        Ok(value) => panic!("expected a refusal, got Ok({value:?})"),
        Err(error) => error.to_string(),
    }
}

fn client() -> GitClient {
    GitClient::new()
}

fn snapshot(directory: &Path) -> Snapshot {
    client().load_snapshot(directory, 100).expect("load snapshot")
}

fn branch_exists(directory: &Path, name: &str) -> bool {
    git_output(directory, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).status.success()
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

/// The summary of the worktree at `folder`, comparing resolved locations.
fn summary_for(summaries: &[WorktreeSummary], folder: &Path) -> WorktreeSummary {
    let wanted = fs::canonicalize(folder).expect("resolve worktree folder");
    summaries
        .iter()
        .find(|summary| fs::canonicalize(&summary.path).map(|resolved| resolved == wanted).unwrap_or(false))
        .cloned()
        .unwrap_or_else(|| panic!("no summary for {}", folder.display()))
}

/// A repository with two commits on `main`, and a worktree for a new branch `feature` at the
/// second commit, placed in a sibling folder of the returned temporary parent.
fn repo_with_feature_worktree() -> (Repo, TempDir, std::path::PathBuf) {
    let repo = Repo::new();
    repo.commit("a.txt", "one\n", "First");
    repo.commit("a.txt", "two\n", "Second");
    let parent = tempfile::tempdir().expect("create parent");
    let destination = parent.path().join("feature-checkout");
    let tip = repo.head();
    client().create_worktree_with_new_branch("feature", &tip, &destination, repo.path()).expect("create worktree");
    (repo, parent, destination)
}

// MARK: Creating

#[test]
fn new_branch_worktree_is_created_at_start_commit() {
    let repo = Repo::new();
    let first = repo.commit("a.txt", "one\n", "First");
    repo.commit("a.txt", "two\n", "Second");
    let parent = tempfile::tempdir().expect("create parent");
    let destination = parent.path().join("new-checkout");

    client().create_worktree_with_new_branch("  topic  ", &first, &destination, repo.path()).expect("create worktree");

    assert!(branch_exists(repo.path(), "topic"));
    let worktrees = snapshot(repo.path()).worktrees;
    let listed = listed_worktree(&worktrees, &destination);
    assert_eq!(listed.branch.as_deref(), Some("topic"));
    assert_eq!(listed.head.as_deref(), Some(first.as_str()));
    assert_eq!(fs::read_to_string(destination.join("a.txt")).expect("read file"), "one\n");
}

#[test]
fn new_branch_worktree_refuses_existing_branch_name() {
    let repo = Repo::new();
    repo.commit("a.txt", "one\n", "First");
    repo.git(&["branch", "taken"]);
    let parent = tempfile::tempdir().expect("create parent");
    let destination = parent.path().join("new-checkout");
    let tip = repo.head();

    let message = error_text(client().create_worktree_with_new_branch("taken", &tip, &destination, repo.path()));
    assert!(message.contains("A branch named taken already exists."), "{message}");
    assert!(!destination.exists());
    assert_eq!(snapshot(repo.path()).worktrees.len(), 1);
}

#[test]
fn new_branch_worktree_refuses_invalid_name_and_creates_nothing() {
    let repo = Repo::new();
    let tip = repo.commit("a.txt", "one\n", "First");
    let parent = tempfile::tempdir().expect("create parent");
    let destination = parent.path().join("new-checkout");

    let _ = error_text(client().create_worktree_with_new_branch("bad..name", &tip, &destination, repo.path()));
    assert!(!destination.exists());
    assert!(!branch_exists(repo.path(), "bad..name"));
    assert_eq!(snapshot(repo.path()).worktrees.len(), 1);
}

#[test]
fn detached_worktree_lists_detached_head_at_start_commit() {
    let repo = Repo::new();
    let first = repo.commit("a.txt", "one\n", "First");
    repo.commit("a.txt", "two\n", "Second");
    let parent = tempfile::tempdir().expect("create parent");
    let destination = parent.path().join("detached-checkout");

    client().create_detached_worktree(&first, &destination, repo.path()).expect("create detached worktree");

    let listed = listed_worktree(&snapshot(repo.path()).worktrees, &destination);
    assert!(listed.is_detached);
    assert!(listed.branch.is_none());
    assert_eq!(listed.head.as_deref(), Some(first.as_str()));
}

// MARK: Locking

#[test]
fn lock_with_reason_is_listed_and_unlock_clears_it() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;

    client().lock_worktree(&linked, "  reserved for review  ", repo.path()).expect("lock worktree");
    let locked = listed_worktree(&snapshot(repo.path()).worktrees, &destination);
    assert!(locked.is_locked);
    assert_eq!(locked.lock_reason.as_deref(), Some("reserved for review"));

    client().unlock_worktree(&linked, repo.path()).expect("unlock worktree");
    let unlocked = listed_worktree(&snapshot(repo.path()).worktrees, &destination);
    assert!(!unlocked.is_locked);
    assert!(unlocked.lock_reason.is_none());
}

#[test]
fn lock_without_reason_leaves_reason_empty() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;

    client().lock_worktree(&linked, "   ", repo.path()).expect("lock worktree");
    let locked = listed_worktree(&snapshot(repo.path()).worktrees, &destination);
    assert!(locked.is_locked);
    assert!(locked.lock_reason.is_none());
}

#[test]
fn locking_main_worktree_is_refused() {
    let (repo, _parent, _destination) = repo_with_feature_worktree();
    let main = snapshot(repo.path()).worktrees[0].path.clone();

    let message = error_text(client().lock_worktree(&main, "nope", repo.path()));
    assert!(message.contains("cannot be locked"), "{message}");
}

#[test]
fn remove_worktree_on_locked_worktree_asks_for_unlock() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    client().lock_worktree(&linked, "keep", repo.path()).expect("lock worktree");

    let message = error_text(client().remove_worktree(&linked, repo.path()));
    assert!(message.contains("Unlock this worktree before removing it."), "{message}");
    assert!(destination.exists());
}

// MARK: Moving

#[test]
fn move_worktree_moves_folder_and_listing_follows() {
    let (repo, parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    let moved = parent.path().join("moved-checkout");

    client().move_worktree(&linked, &moved, repo.path()).expect("move worktree");

    assert!(!destination.exists());
    assert!(moved.join("a.txt").exists());
    let listed = listed_worktree(&snapshot(repo.path()).worktrees, &moved);
    assert_eq!(listed.branch.as_deref(), Some("feature"));
}

#[test]
fn move_worktree_refuses_existing_destination() {
    let (repo, parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    let taken = parent.path().join("taken");
    fs::create_dir_all(&taken).expect("create taken folder");

    let message = error_text(client().move_worktree(&linked, &taken, repo.path()));
    assert!(message.contains("already exists. Choose another folder."), "{message}");
    assert!(destination.exists());
}

#[test]
fn move_worktree_refuses_main_worktree() {
    let (repo, parent, _destination) = repo_with_feature_worktree();
    let main = snapshot(repo.path()).worktrees[0].path.clone();
    let target = parent.path().join("main-moved");

    let message = error_text(client().move_worktree(&main, &target, repo.path()));
    assert!(message.contains("cannot be moved"), "{message}");
    assert!(!target.exists());
}

#[test]
fn move_worktree_refuses_locked_worktree() {
    let (repo, parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    client().lock_worktree(&linked, "", repo.path()).expect("lock worktree");
    let target = parent.path().join("moved-checkout");

    let message = error_text(client().move_worktree(&linked, &target, repo.path()));
    assert!(message.contains("Unlock this worktree before moving it."), "{message}");
    assert!(destination.exists());
}

// MARK: Summaries

#[test]
fn summary_of_clean_worktree_has_zero_counts_and_head_subject() {
    let (repo, _parent, destination) = repo_with_feature_worktree();

    let summaries = client().worktree_summaries(repo.path()).expect("summaries");
    assert_eq!(summaries.len(), 2);
    let summary = summary_for(&summaries, &destination);
    assert_eq!(summary.changed_paths, 0);
    assert_eq!(summary.staged, 0);
    assert_eq!(summary.unstaged, 0);
    assert_eq!(summary.untracked, 0);
    assert_eq!(summary.conflicted, 0);
    assert_eq!(summary.subject.as_deref(), Some("Second"));
    assert!(summary.committed_at.is_some_and(|time| time > 0));
    assert!(summary.upstream.is_none());
    assert!(summary.ahead.is_none() && summary.behind.is_none());
    assert!(summary.status_fingerprint.is_empty());
    assert!(summary.error.is_none());
}

#[test]
fn summary_counts_staged_unstaged_and_untracked() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    write_file(&destination, "staged.txt", "new\n");
    git(&destination, &["add", "--", "staged.txt"]);
    write_file(&destination, "a.txt", "changed\n");
    write_file(&destination, "untracked.txt", "loose\n");

    let summaries = client().worktree_summaries(repo.path()).expect("summaries");
    let summary = summary_for(&summaries, &destination);
    assert_eq!(summary.staged, 1);
    assert_eq!(summary.unstaged, 1);
    assert_eq!(summary.untracked, 1);
    assert_eq!(summary.changed_paths, 3);
    assert!(summary.error.is_none());
}

#[test]
fn summary_of_deleted_folder_reports_error_without_panicking() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    fs::remove_dir_all(&destination).expect("delete worktree folder");

    // The folder is gone, so the summary is found by the path Git listed, not by resolving it.
    let summaries = client().worktree_summaries(repo.path()).expect("summaries");
    let summary = summaries.iter().find(|summary| summary.path == linked).expect("summary for the deleted folder");
    assert_eq!(summary.error.as_deref(), Some("The folder no longer exists."));
    assert_eq!(summary.changed_paths, 0);
}

// MARK: Force removal

#[test]
fn force_remove_keeps_untracked_file_in_snapshot_and_removes_folder() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    write_file(&destination, "scratch.txt", "unsaved work\n");
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    let fingerprint = client()
        .worktree_summaries(repo.path())
        .expect("summaries")
        .into_iter()
        .find(|summary| summary.path == linked)
        .expect("summary")
        .status_fingerprint;

    let info =
        client().force_remove_worktree(&linked, &fingerprint, 10_000_000, repo.path()).expect("force remove").expect("snapshot taken");

    assert!(!destination.exists());
    assert_eq!(snapshot(repo.path()).worktrees.len(), 1);
    let refs = repo.git(&["for-each-ref", "refs/nicegit/snapshots"]);
    assert!(refs.contains(&info.reference), "{refs}");
    assert_eq!(repo.git(&["show", &format!("{}:scratch.txt", info.commit)]), "unsaved work\n");
}

#[test]
fn force_remove_refuses_when_files_changed_after_they_were_shown() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    write_file(&destination, "first.txt", "first\n");
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    let fingerprint = client()
        .worktree_summaries(repo.path())
        .expect("summaries")
        .into_iter()
        .find(|summary| summary.path == linked)
        .expect("summary")
        .status_fingerprint;
    // A file that was not shown changes the status listing, so the removal must be refused.
    write_file(&destination, "later.txt", "later\n");

    let message = error_text(client().force_remove_worktree(&linked, &fingerprint, 10_000_000, repo.path()));
    assert!(message.contains("changed after they were shown"), "{message}");
    assert!(destination.join("first.txt").exists());
    assert!(destination.join("later.txt").exists());
    assert_eq!(snapshot(repo.path()).worktrees.len(), 2);
}

#[test]
fn force_remove_refuses_locked_worktree() {
    let (repo, _parent, destination) = repo_with_feature_worktree();
    write_file(&destination, "scratch.txt", "x\n");
    let linked = listed_worktree(&snapshot(repo.path()).worktrees, &destination).path;
    client().lock_worktree(&linked, "keep", repo.path()).expect("lock worktree");
    let fingerprint = String::from("?\0scratch.txt");

    let message = error_text(client().force_remove_worktree(&linked, &fingerprint, 10_000_000, repo.path()));
    assert!(message.contains("Unlock this worktree before removing it."), "{message}");
    assert!(destination.exists());
}

#[test]
fn repair_and_prune_run_without_error_on_healthy_repository() {
    let (repo, _parent, _destination) = repo_with_feature_worktree();
    client().repair_worktrees(repo.path()).expect("repair worktrees");
    client().prune_worktrees(repo.path()).expect("prune worktrees");
    assert_eq!(snapshot(repo.path()).worktrees.len(), 2);
}

/// Status reads running in the background while a worktree is moved and then removed. Windows
/// cannot rename or delete a folder another process is working in, so without coordination the
/// move or removal failed there and left the folder behind.
#[test]
fn moving_and_removing_wait_for_status_reads_in_the_folder() {
    let (repo, parent, folder) = repo_with_feature_worktree();
    write_file(&folder, "draft.txt", "unsaved\n");
    let listed = listed_worktree(&snapshot(repo.path()).worktrees, &folder).path;
    let stop = std::sync::atomic::AtomicBool::new(false);
    let moved = parent.path().join("moved");
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = client().worktree_summaries(repo.path());
                }
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        let moving = client().move_worktree(&listed, &moved, repo.path());
        let fingerprint =
            moving.as_ref().ok().map(|_| summary_for(&client().worktree_summaries(repo.path()).unwrap(), &moved).status_fingerprint);
        let removing = fingerprint.map(|fingerprint| {
            let moved = listed_worktree(&snapshot(repo.path()).worktrees, &moved).path;
            client().force_remove_worktree(&moved, &fingerprint, 1 << 20, repo.path())
        });
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        moving.expect("the move succeeds while status is being read");
        removing.unwrap().expect("the removal succeeds while status is being read");
    });
    assert!(!folder.exists() && !moved.exists(), "the worktree folder is gone");
}
