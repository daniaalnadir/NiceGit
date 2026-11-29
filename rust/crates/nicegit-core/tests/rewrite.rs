//! Integration tests for history rewriting and undo, run against real repositories in temporary
//! directories: interactive rebase, rebase, cherry-pick, revert, merge previews, and undo.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use nicegit_core::client::GitClient;
use nicegit_core::merge_preview::MergeOutcome;
use nicegit_core::models::{Branch, GitError, Operation, ResetMode, Snapshot, Stash, StashOptions, StatusEntry};
use nicegit_core::rebase::{Expectation, RebaseAction, RebaseOutcome, RebasePlan, RebaseStep};
use nicegit_core::undo::{branch_move_step, BranchDeletion, UndoMode, UndoStep};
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
        let file = self.path().join(relative);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create parent folder");
        }
        fs::write(file, contents).expect("write file");
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path().join(relative)).expect("read file")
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

    /// Like `commit`, with the author and committer dates set to `time` (Unix seconds), so
    /// commits can be ordered by time.
    fn commit_at(&self, relative: &str, contents: &str, message: &str, time: i64) -> String {
        self.write(relative, contents);
        self.git(&["add", "--", relative]);
        let date = format!("@{time} +0000");
        let output = Command::new("git")
            .args(["commit", "--quiet", "-m", message])
            .current_dir(self.path())
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .output()
            .expect("run git commit");
        assert!(output.status.success(), "commit failed: {}", String::from_utf8_lossy(&output.stderr));
        self.head()
    }
}

fn client() -> GitClient {
    GitClient::new()
}

fn snapshot(directory: &Path) -> Snapshot {
    client().load_snapshot(directory, 100).expect("load snapshot")
}

fn local_branch(snapshot: &Snapshot, name: &str) -> Branch {
    snapshot
        .branches
        .iter()
        .find(|branch| !branch.is_remote && branch.name == name)
        .cloned()
        .unwrap_or_else(|| panic!("no local branch {name}"))
}

fn entry(directory: &Path, path: &str) -> StatusEntry {
    client()
        .load_status(directory)
        .expect("load status")
        .into_iter()
        .find(|entry| entry.path == path)
        .unwrap_or_else(|| panic!("no status entry for {path}"))
}

fn branch_exists(directory: &Path, name: &str) -> bool {
    git_output(directory, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).status.success()
}

/// The message of the refusal, panicking if the call succeeded.
fn refusal<T: std::fmt::Debug>(result: Result<T, GitError>) -> String {
    match result {
        Ok(value) => panic!("expected a refusal, got Ok({value:?})"),
        Err(error) => error.to_string(),
    }
}

/// Commit subjects from `base` (exclusive) through HEAD, oldest first.
fn subjects_after(directory: &Path, base: &str) -> Vec<String> {
    git(directory, &["log", "--reverse", "--format=%s", &format!("{base}..HEAD")]).lines().map(str::to_string).collect()
}

/// Commit subjects of the whole history, oldest first.
fn all_subjects(directory: &Path) -> Vec<String> {
    git(directory, &["log", "--reverse", "--format=%s"]).lines().map(str::to_string).collect()
}

/// Commits from `base` (exclusive) through HEAD, oldest first, as full hashes.
fn commits_after(directory: &Path, base: &str) -> Vec<String> {
    git(directory, &["rev-list", "--reverse", &format!("{base}..HEAD")]).lines().map(str::to_string).collect()
}

fn full_message(directory: &Path, commit: &str) -> String {
    git(directory, &["show", "--no-patch", "--format=%B", commit])
}

fn files_at(directory: &Path, commit: &str) -> Vec<String> {
    git(directory, &["ls-tree", "--name-only", commit]).lines().map(str::to_string).collect()
}

/// Builds `base` followed by three commits adding one file each: "Add one", "Add two", "Add three".
/// Returns the base and the three commits, oldest first.
fn linear_history(repo: &Repo) -> (String, String, String, String) {
    let base = repo.commit("base.txt", "base\n", "Base");
    let one = repo.commit("one.txt", "one\n", "Add one");
    let two = repo.commit("two.txt", "two\n", "Add two");
    let three = repo.commit("three.txt", "three\n", "Add three");
    (base, one, two, three)
}

fn plan_after(directory: &Path, base: &str) -> RebasePlan {
    client().interactive_rebase_plan(Some(base), directory).expect("plan rebase")
}

fn step(plan: &RebasePlan, index: usize, action: RebaseAction) -> RebaseStep {
    RebaseStep { commit: plan.commits[index].clone(), action }
}

/// Applies `steps` to the current branch `main`, shown at HEAD.
fn rewrite(repo: &Repo, steps: &[RebaseStep], plan: &RebasePlan) -> Result<(), GitError> {
    let head = repo.head();
    client().interactive_rebase(steps, plan, "main", &head, repo.path()).map(drop)
}

/// Applies `steps` like `rewrite`, returning the outcome, for steps that may stop at an edit.
fn rewrite_outcome(repo: &Repo, steps: &[RebaseStep], plan: &RebasePlan) -> Result<RebaseOutcome, GitError> {
    let head = repo.head();
    client().interactive_rebase(steps, plan, "main", &head, repo.path())
}

// MARK: Interactive rebase

#[test]
fn plan_lists_commits_after_base_oldest_first() {
    let repo = Repo::new();
    let (base, one, two, three) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let hashes: Vec<&str> = plan.commits.iter().map(|commit| commit.hash.as_str()).collect();
    assert_eq!(hashes, [one.as_str(), two.as_str(), three.as_str()]);
    assert_eq!(plan.base.as_deref(), Some(base.as_str()));
    assert_eq!(plan.messages.get(&one).map(String::as_str), Some("Add one"));
    assert!(plan.published_commits.is_empty(), "no commit is on a remote yet");
}

#[test]
fn plan_marks_commits_on_a_remote_as_published() {
    let repo = Repo::new();
    let (base, one, two, _) = linear_history(&repo);
    repo.git(&["update-ref", "refs/remotes/origin/main", &one]);
    let plan = plan_after(repo.path(), &base);
    assert!(plan.published_commits.contains(&one));
    assert!(!plan.published_commits.contains(&two));
}

#[test]
fn plan_refuses_commit_outside_current_history() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    repo.git(&["switch", "-c", "other", &base]);
    let other = repo.commit("other.txt", "other\n", "Other");
    repo.git(&["switch", "main"]);
    let message = refusal(client().interactive_rebase_plan(Some(&other), repo.path()));
    assert!(message.contains("not part of the current branch"), "{message}");
}

#[test]
fn interactive_rebase_reorders_commits() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 1, RebaseAction::Pick), step(&plan, 0, RebaseAction::Pick), step(&plan, 2, RebaseAction::Pick)];
    rewrite(&repo, &steps, &plan).expect("rewrite");
    assert_eq!(subjects_after(repo.path(), &base), ["Add two", "Add one", "Add three"]);
}

#[test]
fn interactive_rebase_rewords_message_keeping_hash_lines() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let message = "Reworded subject\n\nBody line.\n# A line that starts with a hash\n";
    let steps =
        [step(&plan, 0, RebaseAction::Reword(message.to_string())), step(&plan, 1, RebaseAction::Pick), step(&plan, 2, RebaseAction::Pick)];
    rewrite(&repo, &steps, &plan).expect("rewrite");
    let first = commits_after(repo.path(), &base)[0].clone();
    let stored = full_message(repo.path(), &first);
    assert!(stored.starts_with("Reworded subject\n"), "{stored:?}");
    assert!(stored.contains("# A line that starts with a hash"), "{stored:?}");
    assert_eq!(subjects_after(repo.path(), &base), ["Reworded subject", "Add two", "Add three"]);
}

#[test]
fn interactive_rebase_refuses_empty_reword_message() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps =
        [step(&plan, 0, RebaseAction::Reword("   \n".to_string())), step(&plan, 1, RebaseAction::Pick), step(&plan, 2, RebaseAction::Pick)];
    let error = rewrite(&repo, &steps, &plan).expect_err("empty message refused");
    assert_eq!(error, GitError::EmptyCommitMessage);
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add two", "Add three"], "nothing was rewritten");
}

#[test]
fn interactive_rebase_squash_combines_messages() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Pick), step(&plan, 1, RebaseAction::Squash), step(&plan, 2, RebaseAction::Pick)];
    rewrite(&repo, &steps, &plan).expect("rewrite");
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add three"]);
    let first = commits_after(repo.path(), &base)[0].clone();
    let message = full_message(repo.path(), &first);
    assert!(message.contains("Add one") && message.contains("Add two"), "{message:?}");
    let files = files_at(repo.path(), &first);
    assert!(files.contains(&"one.txt".to_string()) && files.contains(&"two.txt".to_string()), "{files:?}");
}

#[test]
fn interactive_rebase_fixup_keeps_only_the_kept_message() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Pick), step(&plan, 1, RebaseAction::Fixup), step(&plan, 2, RebaseAction::Pick)];
    rewrite(&repo, &steps, &plan).expect("rewrite");
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add three"]);
    let first = commits_after(repo.path(), &base)[0].clone();
    assert!(!full_message(repo.path(), &first).contains("Add two"), "fixup discards its message");
    assert!(files_at(repo.path(), &first).contains(&"two.txt".to_string()), "fixup keeps its changes");
}

#[test]
fn interactive_rebase_drop_removes_the_commit_and_its_changes() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Pick), step(&plan, 1, RebaseAction::Drop), step(&plan, 2, RebaseAction::Pick)];
    rewrite(&repo, &steps, &plan).expect("rewrite");
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add three"]);
    assert!(!files_at(repo.path(), "HEAD").contains(&"two.txt".to_string()));
}

#[test]
fn squashing_two_non_adjacent_commits_combines_them() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.commit("a.txt", "a\n", "Add a");
    repo.commit("b.txt", "b\n", "Add b");
    repo.commit("c.txt", "c\n", "Add c");
    repo.commit("d.txt", "d\n", "Add d");
    let plan = plan_after(repo.path(), &base);
    // "Add b" and "Add d" are squashed, so "Add c", which lay between them, moves above the group:
    // the steps are a, b, d (squashed into b), then c.
    let steps = [
        step(&plan, 0, RebaseAction::Pick),
        step(&plan, 1, RebaseAction::Pick),
        step(&plan, 3, RebaseAction::Squash),
        step(&plan, 2, RebaseAction::Pick),
    ];
    rewrite(&repo, &steps, &plan).expect("rewrite");

    let commits = commits_after(repo.path(), &base);
    assert_eq!(commits.len(), 3, "two commits became one: {:?}", subjects_after(repo.path(), &base));
    assert_eq!(subjects_after(repo.path(), &base), ["Add a", "Add b", "Add c"]);
    let message = full_message(repo.path(), &commits[1]);
    assert!(message.contains("Add b") && message.contains("Add d"), "{message:?}");
    let files = files_at(repo.path(), "HEAD");
    for file in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        assert!(files.contains(&file.to_string()), "{file} is kept: {files:?}");
    }
}

#[test]
fn interactive_rebase_refuses_squash_into_nothing() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Squash), step(&plan, 1, RebaseAction::Pick), step(&plan, 2, RebaseAction::Pick)];
    let message = refusal(rewrite(&repo, &steps, &plan).map(|_| ()));
    assert!(message.contains("nothing to squash into"), "{message}");
}

#[test]
fn interactive_rebase_refuses_stale_head_and_dirty_tree() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Pick), step(&plan, 1, RebaseAction::Pick), step(&plan, 2, RebaseAction::Pick)];

    let stale = refusal(client().interactive_rebase(&steps, &plan, "main", &base, repo.path()));
    assert!(stale.contains("changed since this action"), "{stale}");

    repo.write("base.txt", "edited\n");
    let dirty = refusal(rewrite(&repo, &steps, &plan).map(|_| ()));
    assert!(dirty.contains("Commit or stash"), "{dirty}");
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add two", "Add three"]);
}

#[test]
fn interactive_rebase_from_root_rewrites_whole_history() {
    let repo = Repo::new();
    repo.commit("root.txt", "root\n", "Add root");
    repo.commit("one.txt", "one\n", "Add one");
    repo.commit("two.txt", "two\n", "Add two");
    let plan = client().interactive_rebase_plan(None, repo.path()).expect("plan from root");
    assert_eq!(plan.base, None);
    assert_eq!(plan.commits.len(), 3);
    let steps = [
        step(&plan, 0, RebaseAction::Reword("Root reworded".to_string())),
        step(&plan, 1, RebaseAction::Pick),
        step(&plan, 2, RebaseAction::Drop),
    ];
    rewrite(&repo, &steps, &plan).expect("rewrite from root");
    assert_eq!(all_subjects(repo.path()), ["Root reworded", "Add one"]);
}

// MARK: Edit stops

/// Plans "Add one", "Add two", and "Add three" after `base`, keeping "Add one", stopping at
/// "Add two" for an edit, and keeping "Add three", which is then applied after Continue.
fn edit_two_steps(plan: &RebasePlan) -> [RebaseStep; 3] {
    [step(plan, 0, RebaseAction::Pick), step(plan, 1, RebaseAction::Edit), step(plan, 2, RebaseAction::Pick)]
}

#[test]
fn edit_stops_after_the_commit_and_continue_amends_it() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);

    assert_eq!(rewrite_outcome(&repo, &edit_two_steps(&plan), &plan).expect("start"), RebaseOutcome::Stopped);
    assert!(client().rebase_stopped_for_edit(repo.path()), "the rebase waits at the edit");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "Add two", "HEAD is the edited commit");
    assert_eq!(client().checkout_state(repo.path()).expect("state").operation, Some(Operation::Rebase));

    repo.write("two.txt", "two\nedited\n");
    repo.git(&["add", "--", "two.txt"]);
    client().continue_operation(Operation::Rebase, repo.path()).expect("continue");

    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
    assert!(!client().rebase_stopped_for_edit(repo.path()));
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add two", "Add three"], "the message is kept");
    let edited = commits_after(repo.path(), &base)[1].clone();
    assert_eq!(repo.git(&["show", &format!("{edited}:two.txt")]), "two\nedited\n", "the staged change is in the edited commit");
    assert!(files_at(repo.path(), "HEAD").contains(&"three.txt".to_string()), "the commit after the edit is replayed on top");
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn edit_then_abort_restores_the_branch() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let before = repo.head();
    let plan = plan_after(repo.path(), &base);

    assert_eq!(rewrite_outcome(&repo, &edit_two_steps(&plan), &plan).expect("start"), RebaseOutcome::Stopped);
    repo.write("two.txt", "two\nedited\n");
    repo.git(&["add", "--", "two.txt"]);
    client().abort_operation(Operation::Rebase, repo.path()).expect("abort");

    assert_eq!(repo.head(), before, "HEAD returns to the original commit");
    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
    assert!(!client().rebase_stopped_for_edit(repo.path()));
    assert_eq!(repo.read("two.txt"), "two\n", "the edited file is back to its committed contents");
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the staged edit is discarded with the rebase");
}

#[test]
fn edit_followed_by_squash_keeps_the_combined_message() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    let steps = [step(&plan, 0, RebaseAction::Pick), step(&plan, 1, RebaseAction::Edit), step(&plan, 2, RebaseAction::Squash)];

    assert_eq!(rewrite_outcome(&repo, &steps, &plan).expect("start"), RebaseOutcome::Stopped);
    client().continue_operation(Operation::Rebase, repo.path()).expect("continue with no changes");

    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
    assert_eq!(subjects_after(repo.path(), &base), ["Add one", "Add two"], "the squashed commit is folded in");
    let folded = commits_after(repo.path(), &base)[1].clone();
    assert_eq!(full_message(repo.path(), &folded).trim_end(), "Add two\n\nAdd three", "the messages are combined as Squash does");
    let files = files_at(repo.path(), &folded);
    assert!(files.contains(&"two.txt".to_string()) && files.contains(&"three.txt".to_string()), "{files:?}");
}

#[test]
fn continue_with_unstaged_changes_is_refused() {
    let repo = Repo::new();
    let (base, _, _, _) = linear_history(&repo);
    let plan = plan_after(repo.path(), &base);
    assert_eq!(rewrite_outcome(&repo, &edit_two_steps(&plan), &plan).expect("start"), RebaseOutcome::Stopped);
    let stopped_at = repo.head();

    // An edit left unstaged is not part of the commit, so Git refuses to continue.
    repo.write("two.txt", "two\nunstaged\n");
    let message = refusal(client().continue_operation(Operation::Rebase, repo.path()));
    assert!(message.contains("unstaged changes"), "{message}");
    assert_eq!(repo.head(), stopped_at, "the stop is unchanged");
    assert_eq!(client().checkout_state(repo.path()).expect("state").operation, Some(Operation::Rebase), "the rebase is still in progress");
    assert!(client().rebase_stopped_for_edit(repo.path()), "the rebase still waits at the edit");
}

// MARK: Rebase, cherry-pick, and revert

// MARK: Fix up with staged changes

/// Commits `a.txt`, `b.txt`, and `c.txt` on `main`, oldest first, returning their hashes.
fn fixup_history(repo: &Repo) -> (String, String, String) {
    let a = repo.commit("a.txt", "1\n", "Add a");
    let b = repo.commit("b.txt", "b\n", "Add b");
    let c = repo.commit("c.txt", "c\n", "Add c");
    (a, b, c)
}

/// Stages a change to `a.txt` that adds a second line.
fn stage_fix_to_a(repo: &Repo) {
    repo.write("a.txt", "1\n2\n");
    repo.git(&["add", "--", "a.txt"]);
}

/// Folds the staged changes into `target`, with HEAD as the checkout's expected head.
fn fix_up(repo: &Repo, target: &str) -> Result<(), GitError> {
    let head = repo.head();
    client().fixup_into(target, "main", &head, repo.path())
}

/// Hashes of the whole history, oldest first.
fn all_hashes(directory: &Path) -> Vec<String> {
    git(directory, &["rev-list", "--reverse", "HEAD"]).lines().map(str::to_string).collect()
}

#[test]
fn fixup_into_folds_staged_changes_into_an_earlier_commit() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);

    fix_up(&repo, &a).expect("fix up");

    assert_eq!(subjects_after(repo.path(), &base), ["Add a", "Add b", "Add c"], "still three commits after the base");
    let new_a = commits_after(repo.path(), &base)[0].clone();
    assert_ne!(new_a, a, "the commit was rewritten");
    assert_eq!(repo.git(&["show", &format!("{new_a}:a.txt")]), "1\n2\n", "the change is in the earlier commit");
    let files = files_at(repo.path(), "HEAD");
    assert!(files.contains(&"b.txt".to_string()) && files.contains(&"c.txt".to_string()), "later commits keep their files");
    assert_ne!(repo.head(), before, "HEAD moved");
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the working tree is clean");
    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
}

#[test]
fn fixup_into_the_root_commit() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    stage_fix_to_a(&repo);

    fix_up(&repo, &a).expect("fix up the root");

    assert_eq!(all_subjects(repo.path()), ["Add a", "Add b", "Add c"]);
    let root = git(repo.path(), &["rev-list", "--max-parents=0", "HEAD"]).trim().to_string();
    assert_eq!(repo.git(&["show", &format!("{root}:a.txt")]), "1\n2\n", "the root holds the change");
    let files = files_at(repo.path(), "HEAD");
    assert!(files.contains(&"b.txt".to_string()) && files.contains(&"c.txt".to_string()));
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the working tree is clean");
    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
}

#[test]
fn fixup_into_refuses_unstaged_changes() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);
    repo.write("b.txt", "edited but not staged\n");

    let message = refusal(fix_up(&repo, &a));
    assert!(message.contains("Stash or discard the unstaged changes"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "a.txt\n", "the staged change is still staged");
}

#[test]
fn fixup_into_refuses_without_staged_changes() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    // Only an untracked file: it does not count as a staged change.
    repo.write("scratch.txt", "not tracked\n");

    let message = refusal(fix_up(&repo, &a));
    assert!(message.contains("Stage the changes to fold into this commit first"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
}

#[test]
fn fixup_into_refuses_head() {
    let repo = Repo::new();
    let (_, _, c) = fixup_history(&repo);
    let before = repo.head();
    repo.write("c.txt", "c\n2\n");
    repo.git(&["add", "--", "c.txt"]);

    let message = refusal(fix_up(&repo, &c));
    assert!(message.contains("Use Amend to change the latest commit"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
}

#[test]
fn fixup_into_refuses_a_stale_head() {
    let repo = Repo::new();
    let (a, b, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);

    // The expected head is an earlier commit, as if the checkout had moved since the dialog.
    let message = refusal(client().fixup_into(&a, "main", &b, repo.path()));
    assert!(message.contains("changed since this action"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "a.txt\n", "the staged change is still staged");
}

#[test]
fn fixup_into_with_untracked_files_keeps_them() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    stage_fix_to_a(&repo);
    repo.write("scratch.txt", "not tracked\n");

    fix_up(&repo, &a).expect("fix up");

    assert_eq!(repo.read("scratch.txt"), "not tracked\n", "the untracked file is untouched");
    assert_eq!(repo.git(&["status", "--porcelain"]), "?? scratch.txt\n", "only the untracked file remains");
    let new_a = all_hashes(repo.path())[0].clone();
    assert_eq!(repo.git(&["show", &format!("{new_a}:a.txt")]), "1\n2\n");
}

#[test]
fn fixup_into_stops_for_a_conflict() {
    // Commit "Extend a" changes a.txt on top of "Add a". The staged fix changes the same first
    // line, but its context is the later version, so replaying it right after "Add a" conflicts.
    let repo = Repo::new();
    let a = repo.commit("a.txt", "1\n", "Add a");
    repo.commit("a.txt", "1\n2\n", "Extend a");
    repo.commit("c.txt", "c\n", "Add c");
    repo.write("a.txt", "one\n2\n");
    repo.git(&["add", "--", "a.txt"]);

    // A rebase that stops for a conflict stays in progress, so the error says how to finish it and
    // no undo step is recorded: the app offers Continue and Abort for the stopped rebase.
    let message = refusal(fix_up(&repo, &a));
    assert!(message.contains("The rebase stopped"), "{message}");
    assert!(message.contains("Aborting it leaves the staged changes"), "{message}");
    assert_eq!(client().checkout_state(repo.path()).expect("state").operation, Some(Operation::Rebase));

    // Aborting returns to the state the rebase began in, which already has the fixup commit on top.
    // The fix stays as a "fixup! Add a" commit rather than being folded back into "Add a".
    client().abort_operation(Operation::Rebase, repo.path()).expect("abort the rebase");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "fixup! Add a", "the fixup commit is at HEAD");
    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none());
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

/// When Git refuses to start the rebase, no operation is left in progress and HEAD is still the
/// fixup commit, so the fixup commit is taken back and its changes are staged again.
#[cfg(unix)]
#[test]
fn fixup_into_is_taken_back_when_git_refuses_the_rebase() {
    use std::os::unix::fs::PermissionsExt;

    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);
    // A pre-rebase hook that exits with an error stops Git before it begins the rebase.
    let hook = repo.path().join(".git").join("hooks").join("pre-rebase");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("write hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("make hook executable");

    refusal(fix_up(&repo, &a));
    assert_eq!(repo.head(), before, "HEAD is back on the commit it was before the fixup");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "a.txt\n", "the change is staged again");
    assert!(client().checkout_state(repo.path()).expect("state").operation.is_none(), "no rebase is in progress");
}

// MARK: Fixup commits

/// Commits the staged changes as a fixup for `target`, with HEAD as the checkout's expected head.
fn commit_fixup(repo: &Repo, target: &str, skip_hooks: bool) -> Result<(), GitError> {
    let head = repo.head();
    client().commit_fixup(target, "main", &head, skip_hooks, None, repo.path())
}

#[test]
fn commit_fixup_records_a_fixup_commit_for_an_earlier_commit() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);

    commit_fixup(&repo, &a, false).expect("commit the fixup");

    assert_ne!(repo.head(), before, "HEAD moved to the new commit");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "fixup! Add a", "the subject names the target");
    assert_eq!(full_message(repo.path(), "HEAD").trim(), "fixup! Add a", "the message is Git's fixup message alone");
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "1\n2\n", "the staged change is in the fixup commit");
    assert_eq!(repo.git(&["rev-parse", "HEAD^"]).trim(), before, "the fixup sits on the old HEAD");
    assert!(repo.git(&["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn commit_fixup_targets_head_itself() {
    let repo = Repo::new();
    let (_, _, c) = fixup_history(&repo);
    repo.write("c.txt", "c\n2\n");
    repo.git(&["add", "--", "c.txt"]);

    commit_fixup(&repo, &c, false).expect("commit a fixup for HEAD");

    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "fixup! Add c");
}

#[test]
fn commit_fixup_is_folded_in_by_an_autosquash_rebase() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let (a, _, _) = fixup_history(&repo);
    stage_fix_to_a(&repo);
    commit_fixup(&repo, &a, false).expect("commit the fixup");

    // Git's own autosquash, with the todo list accepted as written, folds the commit into its target.
    git(repo.path(), &["-c", "sequence.editor=true", "rebase", "--interactive", "--autosquash", &base]);

    assert_eq!(all_subjects(repo.path()), ["Base", "Add a", "Add b", "Add c"].map(str::to_string), "the fixup is gone");
    assert_eq!(repo.git(&["show", "HEAD~2:a.txt"]), "1\n2\n", "the change is in Add a");
}

#[test]
fn commit_fixup_refuses_without_staged_changes() {
    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    let before = repo.head();
    repo.write("scratch.txt", "not tracked\n");

    let message = refusal(commit_fixup(&repo, &a, false));
    assert!(message.contains("Stage the changes to commit as a fixup first"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
}

#[test]
fn commit_fixup_refuses_a_stale_head() {
    let repo = Repo::new();
    let (a, b, _) = fixup_history(&repo);
    let before = repo.head();
    stage_fix_to_a(&repo);

    let message = refusal(client().commit_fixup(&a, "main", &b, false, None, repo.path()));
    assert!(message.contains("changed since this action"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "a.txt\n", "the staged change is still staged");
}

#[test]
fn commit_fixup_refuses_a_commit_that_is_not_on_the_branch() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side", &base]);
    let side = repo.commit("side.txt", "side\n", "Side work");
    repo.git(&["switch", "main"]);
    repo.commit("main.txt", "main\n", "Main work");
    let before = repo.head();
    repo.write("side.txt", "side\n2\n");
    repo.git(&["add", "--", "side.txt"]);

    let message = refusal(commit_fixup(&repo, &side, false));
    assert!(message.contains("not part of the current branch's history"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
}

#[test]
fn commit_fixup_refuses_a_merge_commit() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side", &base]);
    repo.commit("side.txt", "side\n", "Side work");
    repo.git(&["switch", "main"]);
    repo.commit("main.txt", "main\n", "Main work");
    repo.git(&["merge", "--no-ff", "--no-edit", "side"]);
    let merge = repo.head();
    let before = repo.head();
    repo.write("main.txt", "main\n2\n");
    repo.git(&["add", "--", "main.txt"]);

    let message = refusal(commit_fixup(&repo, &merge, false));
    assert!(message.contains("Merge commits can't be fixed up here"), "{message}");
    assert_eq!(repo.head(), before, "HEAD is unchanged");
}

#[cfg(unix)]
#[test]
fn commit_fixup_runs_hooks_unless_they_are_skipped() {
    use std::os::unix::fs::PermissionsExt;

    let repo = Repo::new();
    let (a, _, _) = fixup_history(&repo);
    stage_fix_to_a(&repo);
    let hook = repo.path().join(".git").join("hooks").join("pre-commit");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("write hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("make hook executable");
    let before = repo.head();

    refusal(commit_fixup(&repo, &a, false));
    assert_eq!(repo.head(), before, "a refused fixup makes no commit");

    commit_fixup(&repo, &a, true).expect("skipping hooks commits the fixup");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "fixup! Add a");
}

#[test]
fn rebase_onto_branch_replays_the_current_branch() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let main_tip = repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["switch", "-c", "feature", &base]);
    let feature_tip = repo.commit("feature.txt", "feature\n", "Feature change");

    let snapshot = snapshot(repo.path());
    let main = local_branch(&snapshot, "main");
    client()
        .start(
            Operation::Rebase,
            "main",
            None,
            false,
            Expectation { branch: Some("feature"), head: Some(&feature_tip), source_branch: Some(&main) },
            repo.path(),
        )
        .expect("rebase onto main");

    assert!(git_output(repo.path(), &["merge-base", "--is-ancestor", &main_tip, "HEAD"]).status.success());
    assert!(files_at(repo.path(), "HEAD").contains(&"feature.txt".to_string()));
}

#[test]
fn rebase_refuses_source_branch_whose_tip_moved() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["switch", "-c", "feature", &base]);
    let feature_tip = repo.commit("feature.txt", "feature\n", "Feature change");

    let snapshot = snapshot(repo.path());
    let mut main = local_branch(&snapshot, "main");
    main.tip = base.clone();
    let message = refusal(client().start(
        Operation::Rebase,
        "main",
        None,
        false,
        Expectation { branch: Some("feature"), head: Some(&feature_tip), source_branch: Some(&main) },
        repo.path(),
    ));
    assert!(message.contains("selected branch changed"), "{message}");
    assert_eq!(repo.head(), feature_tip, "the checkout was not rebased");
}

#[test]
fn cherry_pick_applies_several_commits_oldest_first() {
    let repo = Repo::new();
    let base = repo.commit_at("base.txt", "base\n", "Base", 1_700_000_000);
    repo.git(&["switch", "-c", "side", &base]);
    let first = repo.commit_at("s1.txt", "one\n", "Side one", 1_700_000_100);
    let second = repo.commit_at("s2.txt", "two\n", "Side two", 1_700_000_200);
    let third = repo.commit_at("s3.txt", "three\n", "Side three", 1_700_000_300);
    repo.git(&["switch", "main"]);

    client().cherry_pick(&[third.clone(), first.clone(), second.clone()], Some(&base), "main", false, repo.path()).expect("cherry-pick");
    assert_eq!(subjects_after(repo.path(), &base), ["Side one", "Side two", "Side three"]);
}

#[test]
fn cherry_pick_record_origin_names_each_original_commit() {
    let repo = Repo::new();
    let base = repo.commit_at("base.txt", "base\n", "Base", 1_700_000_000);
    repo.git(&["switch", "-c", "side", &base]);
    let first = repo.commit_at("s1.txt", "one\n", "Side one", 1_700_000_100);
    let second = repo.commit_at("s2.txt", "two\n", "Side two", 1_700_000_200);
    repo.git(&["switch", "main"]);

    client().cherry_pick(&[second.clone(), first.clone()], Some(&base), "main", true, repo.path()).expect("cherry-pick");
    let picked = commits_after(repo.path(), &base);
    assert_eq!(picked.len(), 2);
    assert!(full_message(repo.path(), &picked[0]).trim_end().ends_with(&format!("(cherry picked from commit {first})")));
    assert!(full_message(repo.path(), &picked[1]).trim_end().ends_with(&format!("(cherry picked from commit {second})")));
}

#[test]
fn cherry_pick_without_record_origin_leaves_the_message_alone() {
    let repo = Repo::new();
    let base = repo.commit_at("base.txt", "base\n", "Base", 1_700_000_000);
    repo.git(&["switch", "-c", "side", &base]);
    let side = repo.commit_at("s1.txt", "one\n", "Side one", 1_700_000_100);
    repo.git(&["switch", "main"]);

    client().cherry_pick(std::slice::from_ref(&side), Some(&base), "main", false, repo.path()).expect("cherry-pick");
    assert_eq!(full_message(repo.path(), &repo.head()).trim_end(), "Side one");
}

/// A repository whose `main` merged `side` as "Merge side work", then moved to the merge's first
/// parent on `backport`, which lacks the side change. Returns the repository, the merge, and the
/// first parent.
fn merge_to_backport() -> (Repo, String, String) {
    let repo = Repo::new();
    let base = repo.commit_at("base.txt", "base\n", "Base", 1_700_000_000);
    repo.git(&["switch", "-c", "side", &base]);
    repo.commit_at("side.txt", "side\n", "Side change", 1_700_000_100);
    repo.git(&["switch", "main"]);
    let main_tip = repo.commit_at("main.txt", "main\n", "Main change", 1_700_000_200);
    repo.git(&["merge", "--no-ff", "--no-edit", "-m", "Merge side work", "side"]);
    let merge = repo.head();
    repo.git(&["switch", "-c", "backport", &main_tip]);
    (repo, merge, main_tip)
}

#[test]
fn cherry_pick_of_merge_with_record_origin_names_the_merge() {
    let (repo, merge, main_tip) = merge_to_backport();
    client()
        .start(
            Operation::CherryPick,
            &merge,
            Some(1),
            true,
            Expectation { branch: Some("backport"), head: Some(&main_tip), source_branch: None },
            repo.path(),
        )
        .expect("cherry-pick merge with mainline 1");
    assert!(files_at(repo.path(), "HEAD").contains(&"side.txt".to_string()), "the side change is picked");
    assert!(full_message(repo.path(), &repo.head()).trim_end().ends_with(&format!("(cherry picked from commit {merge})")));
}

#[test]
fn cherry_pick_of_merge_without_record_origin_leaves_the_message_alone() {
    let (repo, merge, main_tip) = merge_to_backport();
    client()
        .start(
            Operation::CherryPick,
            &merge,
            Some(1),
            false,
            Expectation { branch: Some("backport"), head: Some(&main_tip), source_branch: None },
            repo.path(),
        )
        .expect("cherry-pick merge with mainline 1");
    assert!(files_at(repo.path(), "HEAD").contains(&"side.txt".to_string()), "the side change is picked");
    assert_eq!(full_message(repo.path(), &repo.head()).trim_end(), "Merge side work");
}

#[test]
fn revert_of_merge_ignores_record_origin() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side"]);
    repo.commit("side.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["merge", "--no-ff", "--no-edit", "side"]);
    let merge = repo.head();

    client()
        .start(
            Operation::Revert,
            &merge,
            Some(1),
            true,
            Expectation { branch: Some("main"), head: Some(&merge), source_branch: None },
            repo.path(),
        )
        .expect("revert merge with mainline 1");
    let message = full_message(repo.path(), &repo.head());
    assert!(message.starts_with("Revert"), "{message}");
    assert!(!message.contains("cherry picked from"), "{message}");
}

#[test]
fn cherry_pick_refuses_stale_head() {
    let repo = Repo::new();
    let base = repo.commit_at("base.txt", "base\n", "Base", 1_700_000_000);
    repo.git(&["switch", "-c", "side", &base]);
    let side = repo.commit_at("s1.txt", "one\n", "Side one", 1_700_000_100);
    repo.git(&["switch", "main"]);
    let message = refusal(client().cherry_pick(std::slice::from_ref(&side), Some(&side), "main", true, repo.path()));
    assert!(message.contains("changed since this action"), "{message}");
    assert_eq!(repo.head(), base);
}

#[test]
fn revert_commits_undoes_several_commits_newest_first() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    repo.commit("a.txt", "one\n", "Add a");
    let edited = repo.commit("a.txt", "two\n", "Edit a");
    let added = repo.commit("c.txt", "c\n", "Add c");
    let head = repo.head();
    client().revert_commits(&[edited, added], Some(&head), "main", repo.path()).expect("revert");
    assert_eq!(repo.read("a.txt"), "one\n", "the edit is undone");
    assert!(!files_at(repo.path(), "HEAD").contains(&"c.txt".to_string()), "the addition is undone");
    let subjects = subjects_after(repo.path(), &head);
    assert_eq!(subjects.len(), 2, "{subjects:?}");
    assert!(subjects.iter().all(|subject| subject.starts_with("Revert")), "{subjects:?}");
    // Oldest first: the later commit's revert is made first, so it is the first new commit.
    assert_eq!(subjects[0], "Revert \"Add c\"", "{subjects:?}");
    assert!(git(repo.path(), &["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn revert_commits_refuses_a_commit_not_on_the_branch() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side", &base]);
    let side = repo.commit("s1.txt", "one\n", "Side one");
    repo.git(&["switch", "main"]);
    let message = refusal(client().revert_commits(&[side, base.clone()], Some(&base), "main", repo.path()));
    assert!(message.contains("Only commits already on main can be reverted."), "{message}");
    assert_eq!(repo.head(), base);
    assert!(!repo.path().join("s1.txt").exists(), "nothing was reverted");
}

#[test]
fn revert_commits_refuses_a_merge_with_others() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side"]);
    repo.commit("side.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["merge", "--no-ff", "--no-edit", "side"]);
    let merge = repo.head();
    let later = repo.commit("later.txt", "later\n", "Later change");
    let message = refusal(client().revert_commits(&[merge, later.clone()], Some(&later), "main", repo.path()));
    assert!(message.contains("Merge commits cannot be reverted together with others"), "{message}");
    assert_eq!(repo.head(), later);
}

#[test]
fn revert_commits_stops_for_a_conflict() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let added = repo.commit("a.txt", "one\n", "Add a");
    // Not selected, so it stays: reverting the addition of a.txt now conflicts with this edit.
    repo.commit("a.txt", "two\n", "Edit a");
    let extra = repo.commit("c.txt", "c\n", "Add c");
    let head = repo.head();
    let message = refusal(client().revert_commits(&[added, extra], Some(&head), "main", repo.path()));
    assert!(message.contains("The revert sequence stopped"), "{message}");
    assert_eq!(client().current_operation(repo.path()).expect("operation"), Some(Operation::Revert));
    client().abort_operation(Operation::Revert, repo.path()).expect("abort the revert");
    assert_eq!(repo.head(), head, "abort restores HEAD");
    assert_eq!(client().current_operation(repo.path()).expect("operation"), None);
}

#[test]
fn revert_commits_checks_the_expected_head() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let change = repo.commit("one.txt", "one\n", "Add one");
    let message = refusal(client().revert_commits(std::slice::from_ref(&change), Some(&base), "main", repo.path()));
    assert!(message.contains("changed since this action"), "{message}");
    assert_eq!(repo.head(), change);
}

#[test]
fn revert_undoes_one_commit() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let change = repo.commit("one.txt", "one\n", "Add one");
    client()
        .start(
            Operation::Revert,
            &change,
            None,
            false,
            Expectation { branch: Some("main"), head: Some(&change), source_branch: None },
            repo.path(),
        )
        .expect("revert");
    assert!(!files_at(repo.path(), "HEAD").contains(&"one.txt".to_string()));
    assert!(git(repo.path(), &["log", "-1", "--format=%s"]).starts_with("Revert"));
}

#[test]
fn revert_of_merge_keeps_the_chosen_parent_side() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side"]);
    repo.commit("side.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["merge", "--no-ff", "--no-edit", "side"]);
    let merge = repo.head();

    client()
        .start(
            Operation::Revert,
            &merge,
            Some(1),
            false,
            Expectation { branch: Some("main"), head: Some(&merge), source_branch: None },
            repo.path(),
        )
        .expect("revert merge with mainline 1");
    let files = files_at(repo.path(), "HEAD");
    assert!(files.contains(&"main.txt".to_string()), "{files:?}");
    assert!(!files.contains(&"side.txt".to_string()), "{files:?}");
}

#[test]
fn is_published_reports_commits_contained_by_a_remote_branch() {
    let repo = Repo::new();
    let (_, one, two, _) = linear_history(&repo);
    repo.git(&["update-ref", "refs/remotes/origin/main", &one]);
    assert!(client().is_published(&one, repo.path()).expect("check"));
    assert!(!client().is_published(&two, repo.path()).expect("check"));
}

// MARK: Merge preview

#[test]
fn merge_preview_reports_up_to_date_when_source_is_contained() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.commit("main.txt", "main\n", "Main change");
    let preview = client().preview_merge(&base, repo.path()).expect("preview");
    assert_eq!(preview.outcome, MergeOutcome::UpToDate);
    assert_eq!(preview.changed_file_count, 0);
    assert!(!preview.blocked_by_ignored_files);
    assert!(!preview.is_estimate);
}

#[test]
fn merge_preview_reports_fast_forward_with_file_count() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "feature"]);
    repo.commit("f1.txt", "one\n", "Feature one");
    repo.commit("f2.txt", "two\n", "Feature two");
    repo.git(&["switch", "main"]);
    assert_eq!(repo.head(), base);
    let preview = client().preview_merge("feature", repo.path()).expect("preview");
    assert_eq!(preview.outcome, MergeOutcome::FastForward);
    assert_eq!(preview.changed_file_count, 2);
}

#[test]
fn merge_preview_reports_clean_merge_with_changed_files() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["switch", "-c", "side", &base]);
    repo.commit("side.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    let preview = client().preview_merge("side", repo.path()).expect("preview");
    assert_eq!(preview.outcome, MergeOutcome::Clean);
    assert_eq!(preview.changed_file_count, 1, "only side.txt would be added to the checkout");
}

#[test]
fn merge_preview_reports_expected_conflicts() {
    let repo = Repo::new();
    let base = repo.commit("a.txt", "base\n", "Base");
    repo.commit("a.txt", "main\n", "Main change");
    repo.git(&["switch", "-c", "side", &base]);
    repo.commit("a.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    let preview = client().preview_merge("side", repo.path()).expect("preview");
    assert_eq!(preview.outcome, MergeOutcome::Conflicts(vec!["a.txt".to_string()]));
}

#[test]
fn rebase_preview_is_marked_as_an_estimate() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.commit("main.txt", "main\n", "Main change");
    repo.git(&["switch", "-c", "side", &base]);
    repo.commit("side.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    let preview = client().preview_rebase("side", repo.path()).expect("preview");
    assert!(preview.is_estimate);
    assert_eq!(preview.outcome, MergeOutcome::Clean);
}

// MARK: Undo of branch moves

/// Moves `main` from `before` to `after` with a real commit, and returns the snapshots taken.
fn commit_and_snapshots(repo: &Repo, relative: &str, message: &str) -> (Snapshot, Snapshot) {
    let before = snapshot(repo.path());
    repo.commit(relative, "content\n", message);
    (before, snapshot(repo.path()))
}

#[test]
fn undo_commit_keeps_its_changes_staged_and_redo_restores_it() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let first = repo.commit("one.txt", "one\n", "Add one");
    let (before, after) = commit_and_snapshots(&repo, "two.txt", "Add two");
    let second = repo.head();
    let recorded = branch_move_step(&before, &after, UndoMode::Soft).expect("commit is recorded");
    assert_eq!(
        recorded,
        UndoStep::BranchMove { branch: "main".to_string(), before: first.clone(), after: second.clone(), mode: UndoMode::Soft }
    );

    let redo = client().undo_step(&recorded, repo.path()).expect("undo commit");
    assert_eq!(repo.head(), first);
    assert!(git(repo.path(), &["diff", "--cached", "--name-only"]).contains("two.txt"), "the commit's changes stay staged");

    let undone_again = client().undo_step(&redo, repo.path()).expect("redo commit");
    assert_eq!(repo.head(), second);
    assert_eq!(undone_again, recorded, "undoing the redo gives back the original step");
}

#[test]
fn undo_hard_reset_restores_files_and_redo_removes_them_again() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let first = repo.commit("one.txt", "one\n", "Add one");
    let second = repo.commit("two.txt", "two\n", "Add two");
    let before = snapshot(repo.path());
    client().reset(&first, ResetMode::Hard, "main", &second, repo.path()).expect("hard reset");
    let after = snapshot(repo.path());
    assert!(!repo.path().join("two.txt").exists());

    let recorded = branch_move_step(&before, &after, UndoMode::for_reset(ResetMode::Hard)).expect("reset is recorded");
    assert_eq!(
        recorded,
        UndoStep::BranchMove { branch: "main".to_string(), before: second.clone(), after: first.clone(), mode: UndoMode::Keep }
    );
    let redo = client().undo_step(&recorded, repo.path()).expect("undo hard reset");
    assert_eq!(repo.head(), second);
    assert_eq!(repo.read("two.txt"), "two\n");

    client().undo_step(&redo, repo.path()).expect("redo hard reset");
    assert_eq!(repo.head(), first);
    assert!(!repo.path().join("two.txt").exists());
}

#[test]
fn undo_soft_reset_keeps_changes_staged() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let first = repo.commit("one.txt", "one\n", "Add one");
    let second = repo.commit("two.txt", "two\n", "Add two");
    let before = snapshot(repo.path());
    client().reset(&first, ResetMode::Soft, "main", &second, repo.path()).expect("soft reset");
    let after = snapshot(repo.path());
    let recorded = branch_move_step(&before, &after, UndoMode::for_reset(ResetMode::Soft)).expect("reset is recorded");
    client().undo_step(&recorded, repo.path()).expect("undo soft reset");
    assert_eq!(repo.head(), second);
    assert!(git(repo.path(), &["diff", "--cached", "--name-only"]).is_empty());
}

#[test]
fn undo_mixed_reset_leaves_a_clean_tree() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let first = repo.commit("one.txt", "one\n", "Add one");
    let second = repo.commit("two.txt", "two\n", "Add two");
    let before = snapshot(repo.path());
    client().reset(&first, ResetMode::Mixed, "main", &second, repo.path()).expect("mixed reset");
    let after = snapshot(repo.path());
    let recorded = branch_move_step(&before, &after, UndoMode::for_reset(ResetMode::Mixed)).expect("reset is recorded");
    client().undo_step(&recorded, repo.path()).expect("undo mixed reset");
    assert_eq!(repo.head(), second);
    assert_eq!(git(repo.path(), &["status", "--porcelain"]), "");
}

#[test]
fn undo_refuses_when_the_branch_moved_since_it_was_recorded() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let second = repo.commit("two.txt", "two\n", "Add two");
    let stale = UndoStep::BranchMove { branch: "main".to_string(), before: base.clone(), after: base.clone(), mode: UndoMode::Soft };
    let message = refusal(client().undo_step(&stale, repo.path()));
    assert!(message.contains("changed"), "{message}");
    assert_eq!(repo.head(), second, "the branch was not moved");
}

#[test]
fn no_undo_step_is_recorded_while_an_operation_is_in_progress() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "side"]);
    repo.commit("a.txt", "side\n", "Side change");
    repo.git(&["switch", "main"]);
    repo.commit("a.txt", "main\n", "Main change");
    let before = snapshot(repo.path());
    let merge = git_output(repo.path(), &["merge", "--no-edit", "side"]);
    assert!(!merge.status.success(), "the merge should conflict");
    let after = snapshot(repo.path());
    assert!(after.operation.is_some());
    assert_eq!(branch_move_step(&before, &after, UndoMode::Keep), None);
}

// MARK: Undo of branch deletions

fn deletion_of(repo: &Repo, name: &str) -> BranchDeletion {
    let snapshot = snapshot(repo.path());
    let branch = local_branch(&snapshot, name);
    client().delete_branch_keeping_undo(&branch, false, repo.path()).expect("delete branch")
}

#[test]
fn undo_branch_deletion_restores_branch_and_upstream_settings() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["branch", "feature", &base]);
    repo.git(&["config", "branch.feature.remote", "origin"]);
    repo.git(&["config", "branch.feature.merge", "refs/heads/feature"]);

    let deletion = deletion_of(&repo, "feature");
    assert_eq!(deletion.upstream_remote.as_deref(), Some("origin"));
    assert_eq!(deletion.upstream_merge.as_deref(), Some("refs/heads/feature"));
    assert!(!branch_exists(repo.path(), "feature"));

    let recorded = UndoStep::BranchDeletions(vec![deletion]);
    let redo = client().undo_step(&recorded, repo.path()).expect("restore branch");
    assert_eq!(git(repo.path(), &["rev-parse", "refs/heads/feature"]).trim(), base);
    assert_eq!(git(repo.path(), &["config", "branch.feature.remote"]).trim(), "origin");
    assert_eq!(git(repo.path(), &["config", "branch.feature.merge"]).trim(), "refs/heads/feature");

    client().undo_step(&redo, repo.path()).expect("delete again");
    assert!(!branch_exists(repo.path(), "feature"));
}

#[test]
fn undo_branch_deletion_refuses_when_the_name_is_reused() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["branch", "feature", &base]);
    let deletion = deletion_of(&repo, "feature");
    let later = repo.commit("two.txt", "two\n", "Add two");
    repo.git(&["branch", "feature", &later]);

    let message = refusal(client().undo_step(&UndoStep::BranchDeletions(vec![deletion]), repo.path()));
    assert!(message.contains("exists again"), "{message}");
    assert_eq!(git(repo.path(), &["rev-parse", "refs/heads/feature"]).trim(), later, "the reused branch is untouched");
}

#[test]
fn redo_branch_deletion_refuses_when_the_restored_branch_moved() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["branch", "feature", &base]);
    let deletion = deletion_of(&repo, "feature");
    let redo = client().undo_step(&UndoStep::BranchDeletions(vec![deletion]), repo.path()).expect("restore");
    let moved = repo.commit("two.txt", "two\n", "Add two");
    repo.git(&["update-ref", "refs/heads/feature", &moved, &base]);

    let message = refusal(client().undo_step(&redo, repo.path()));
    assert!(message.contains("changed after it was restored"), "{message}");
    assert_eq!(git(repo.path(), &["rev-parse", "refs/heads/feature"]).trim(), moved);
}

#[test]
fn force_deleted_unmerged_branch_is_restored_at_its_tip() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    repo.git(&["switch", "-c", "feature", &base]);
    let tip = repo.commit("feature.txt", "feature\n", "Feature change");
    repo.git(&["switch", "main"]);

    let snapshot = snapshot(repo.path());
    let branch = local_branch(&snapshot, "feature");
    let deletion = client().delete_branch_keeping_undo(&branch, true, repo.path()).expect("force delete");
    assert!(!branch_exists(repo.path(), "feature"));
    client().undo_step(&UndoStep::BranchDeletions(vec![deletion]), repo.path()).expect("restore");
    assert_eq!(git(repo.path(), &["rev-parse", "refs/heads/feature"]).trim(), tip);
}

#[test]
fn deleting_the_checked_out_branch_switches_to_the_target_first() {
    let repo = Repo::new();
    let base = repo.commit("base.txt", "base\n", "Base");
    let main = git(repo.path(), &["symbolic-ref", "--short", "HEAD"]).trim().to_string();
    repo.git(&["switch", "-c", "feature"]);
    repo.write("draft.txt", "kept\n");
    let snapshot = snapshot(repo.path());
    let feature = local_branch(&snapshot, "feature");
    let target = local_branch(&snapshot, &main);

    let (deletion, stashed) =
        client().switch_and_delete_branch_keeping_undo(&feature, &target, Some(&base), repo.path()).expect("switch and delete");
    assert_eq!(git(repo.path(), &["symbolic-ref", "--short", "HEAD"]).trim(), main);
    assert!(!branch_exists(repo.path(), "feature"));
    assert!(stashed, "the untracked file was saved in a stash, as checkout does");
    assert!(git(repo.path(), &["stash", "list"]).lines().count() == 1);
    client().undo_step(&UndoStep::BranchDeletions(vec![deletion]), repo.path()).expect("restore");
    assert!(branch_exists(repo.path(), "feature"));
}

#[test]
fn an_unmerged_checked_out_branch_is_left_checked_out() {
    let repo = Repo::new();
    repo.commit("base.txt", "base\n", "Base");
    let main = git(repo.path(), &["symbolic-ref", "--short", "HEAD"]).trim().to_string();
    repo.git(&["switch", "-c", "feature"]);
    let tip = repo.commit("feature.txt", "work\n", "Work");
    let snapshot = snapshot(repo.path());
    let feature = local_branch(&snapshot, "feature");
    let target = local_branch(&snapshot, &main);

    let error = client().switch_and_delete_branch_keeping_undo(&feature, &target, Some(&tip), repo.path()).unwrap_err();
    assert!(error.to_string().contains("not in"), "{error}");
    assert_eq!(git(repo.path(), &["symbolic-ref", "--short", "HEAD"]).trim(), "feature", "the checkout is unchanged");
    assert!(branch_exists(repo.path(), "feature"));
}

// MARK: Undo of discards

#[test]
fn discard_undo_restores_the_discarded_edit() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    repo.write("a.txt", "changed\n");
    let undo = client().discard_keeping_undo(&entry(repo.path(), "a.txt"), repo.path()).expect("discard").expect("undo available");
    assert_eq!(repo.read("a.txt"), "base\n");

    client().undo_discard(&undo, repo.path()).expect("undo discard");
    assert_eq!(repo.read("a.txt"), "changed\n");
}

#[test]
fn discard_undo_restores_staged_and_unstaged_versions() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    repo.write("a.txt", "staged\n");
    repo.git(&["add", "--", "a.txt"]);
    repo.write("a.txt", "working\n");
    let undo = client().discard_keeping_undo(&entry(repo.path(), "a.txt"), repo.path()).expect("discard").expect("undo available");
    assert_eq!(repo.read("a.txt"), "base\n");
    assert_eq!(git(repo.path(), &["show", ":a.txt"]), "base\n");

    client().undo_discard(&undo, repo.path()).expect("undo discard");
    assert_eq!(repo.read("a.txt"), "working\n");
    assert_eq!(git(repo.path(), &["show", ":a.txt"]), "staged\n");
}

#[test]
fn discard_undo_restores_an_untracked_file() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    repo.write("new.txt", "new\n");
    let undo = client().discard_keeping_undo(&entry(repo.path(), "new.txt"), repo.path()).expect("discard").expect("undo available");
    assert!(!repo.path().join("new.txt").exists());

    client().undo_discard(&undo, repo.path()).expect("undo discard");
    assert_eq!(repo.read("new.txt"), "new\n");
    assert!(git(repo.path(), &["status", "--porcelain"]).contains("?? new.txt"));
}

#[test]
fn discard_undo_refuses_when_the_file_changed_again() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    repo.write("a.txt", "changed\n");
    let undo = client().discard_keeping_undo(&entry(repo.path(), "a.txt"), repo.path()).expect("discard").expect("undo available");
    repo.write("a.txt", "newer\n");

    let message = refusal(client().undo_discard(&undo, repo.path()));
    assert!(message.contains("changed after it was discarded"), "{message}");
    assert_eq!(repo.read("a.txt"), "newer\n", "newer work is not overwritten");
}

// MARK: Undo of stash deletions

/// Saves a stash that changes `a.txt` to `contents`, returning it as the newest listed stash.
fn stash_listed_as(repo: &Repo, contents: &str, message: &str) -> Stash {
    repo.write("a.txt", contents);
    client().save_stash(message, StashOptions::default(), repo.path()).expect("save stash");
    client().list_stashes(repo.path()).expect("list stashes").into_iter().next().expect("the new stash")
}

fn listed_hashes(directory: &Path) -> Vec<String> {
    client().list_stashes(directory).expect("list stashes").into_iter().map(|stash| stash.hash).collect()
}

#[test]
fn undo_stash_deletion_lists_the_stash_again_and_redo_drops_it() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    let stash = stash_listed_as(&repo, "changed\n", "Keep this");
    let deletion = client().drop_stash_keeping_undo(&stash, repo.path()).expect("delete stash");
    assert!(listed_hashes(repo.path()).is_empty(), "the stash is deleted");

    let redo = client().undo_step(&UndoStep::StashDeletion(deletion), repo.path()).expect("restore stash");
    let restored = client().list_stashes(repo.path()).expect("list stashes");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].hash, stash.hash, "the same commit comes back");
    assert_eq!(restored[0].message, stash.message, "it is listed under the same text");

    client().apply_stash(&restored[0], repo.path()).expect("apply restored stash");
    assert_eq!(repo.read("a.txt"), "changed\n", "its change applies");

    client().undo_step(&redo, repo.path()).expect("delete again");
    assert!(listed_hashes(repo.path()).is_empty(), "redo deletes it again");
}

#[test]
fn undo_stash_deletion_returns_the_older_stash_as_the_newest_and_keeps_the_other() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    let older = stash_listed_as(&repo, "older\n", "Older work");
    let newer = stash_listed_as(&repo, "newer\n", "Newer work");
    let deletion = client().drop_stash_keeping_undo(&older, repo.path()).expect("delete older stash");
    assert_eq!(listed_hashes(repo.path()), vec![newer.hash.clone()]);

    client().undo_step(&UndoStep::StashDeletion(deletion), repo.path()).expect("restore older stash");
    let listed = client().list_stashes(repo.path()).expect("list stashes");
    assert_eq!(listed.iter().map(|stash| stash.hash.as_str()).collect::<Vec<_>>(), [older.hash.as_str(), newer.hash.as_str()]);
    assert_eq!(listed[0].message, older.message, "the older stash is the newest now");
    assert_eq!(listed[1].message, newer.message, "the other stash is undisturbed");
}

#[test]
fn undo_stash_deletion_refuses_while_the_stash_is_listed() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    let stash = stash_listed_as(&repo, "changed\n", "Keep this");
    let deletion = client().drop_stash_keeping_undo(&stash, repo.path()).expect("delete stash");
    client().undo_step(&UndoStep::StashDeletion(deletion.clone()), repo.path()).expect("restore stash");

    let message = refusal(client().undo_step(&UndoStep::StashDeletion(deletion), repo.path()));
    assert!(message.contains("already in the stash list"), "{message}");
    assert_eq!(listed_hashes(repo.path()), [stash.hash], "the listed stash is untouched");
}

#[test]
fn undo_stash_deletion_refuses_once_the_stash_commit_is_pruned() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    let stash = stash_listed_as(&repo, "changed\n", "Keep this");
    let deletion = client().drop_stash_keeping_undo(&stash, repo.path()).expect("delete stash");
    repo.git(&["reflog", "expire", "--expire=now", "--all"]);
    repo.git(&["gc", "--prune=now", "-q"]);

    let message = refusal(client().undo_step(&UndoStep::StashDeletion(deletion), repo.path()));
    assert!(message.contains("no longer in this repository"), "{message}");
    assert!(listed_hashes(repo.path()).is_empty());
}

#[test]
fn redo_stash_deletion_refuses_when_the_restored_stash_is_no_longer_listed() {
    let repo = Repo::new();
    repo.commit("a.txt", "base\n", "Base");
    let stash = stash_listed_as(&repo, "changed\n", "Keep this");
    let deletion = client().drop_stash_keeping_undo(&stash, repo.path()).expect("delete stash");
    let redo = client().undo_step(&UndoStep::StashDeletion(deletion), repo.path()).expect("restore stash");
    repo.git(&["stash", "drop", "-q"]);

    let message = refusal(client().undo_step(&redo, repo.path()));
    assert!(message.contains("no longer in the stash list"), "{message}");
    assert!(listed_hashes(repo.path()).is_empty());
}
