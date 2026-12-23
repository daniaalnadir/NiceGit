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

#[test]
fn combined_trial_is_detached_and_preserves_selected_checkout() {
    use nicegit_core::mission::*;
    let (repo, base) = repo_with_commit();
    let path = repo.path();
    git(path, &["switch", "-c", "agent/one"]);
    let one = commit_in(path, "first.txt", b"one", "First");
    git(path, &["switch", "-c", "agent/two", "main"]);
    let two = commit_in(path, "second.txt", b"two", "Second");
    git(path, &["switch", "main"]);
    write_file(path, "a.txt", b"local");
    git(path, &["add", "a.txt"]);
    write_file(path, "a.txt", b"later");
    let before = git(path, &["write-tree"]);
    let original = git(path, &["worktree", "list", "--porcelain"]);
    let trial = simulate(path, &base, &[("agent/one".into(), one), ("agent/two".into(), two)]).unwrap();
    assert!(trial.clean());
    assert_eq!(trial.changed, 2);
    let contents = test_trial(path, &trial, |dir| {
        let both = dir.join("first.txt").is_file() && dir.join("second.txt").is_file();
        write_file(dir, "test-output", b"temporary");
        both
    })
    .unwrap();
    assert!(contents);
    assert_eq!(git(path, &["worktree", "list", "--porcelain"]), original);
    assert_eq!(git(path, &["write-tree"]), before);
    assert_eq!(std::fs::read(path.join("a.txt")).unwrap(), b"later");
    assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), base);
}

#[test]
fn trial_reports_conflicts_and_rejects_stale_sources() {
    use nicegit_core::mission::*;
    let (repo, base) = repo_with_commit();
    let path = repo.path();
    git(path, &["switch", "-c", "agent/a"]);
    let a = commit_in(path, "a.txt", b"alpha", "Alpha");
    git(path, &["switch", "-c", "agent/b", "main"]);
    let b = commit_in(path, "a.txt", b"beta", "Beta");
    git(path, &["switch", "main"]);
    let plan = [("agent/a".into(), a), ("agent/b".into(), b)];
    let preview = simulate(path, &base, &plan).unwrap();
    assert!(!preview.clean());
    assert_eq!(preview.steps[1].1, ["a.txt"]);
    assert!(test_trial(path, &preview, |_| panic!("must not run")).is_err());
    git(path, &["branch", "-f", "agent/b", "main"]);
    assert!(simulate(path, &base, &plan).is_err());
}

#[test]
fn review_invalidates_same_size_edits_and_groups_only_selected_files() {
    use nicegit_core::mission::*;
    let (repo, _) = repo_with_commit();
    let path = repo.path();
    write_file(path, "a.txt", b"two\n");
    write_file(path, "extra.rs", b"pub fn check() {}\n");
    let s = snapshot(path);
    let first = changes(path).unwrap();
    assert!(first.iter().any(|f| f.symbols == ["+ fn check"]));
    let key = |rows: Vec<Change>| rows.into_iter().find(|r| r.path == "a.txt").unwrap().signature;
    let old = key(first);
    write_file(path, "a.txt", b"new\n");
    assert!(prepare_group(path, &s, &[("a.txt".into(), old)]).is_err());
    let next = key(changes(path).unwrap());
    prepare_group(path, &s, &[("a.txt".into(), next)]).unwrap();
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]).trim(), "a.txt");
}

#[test]
fn cli_metrics_distinguish_missing_usage_from_reported_zero() {
    use nicegit_core::mission::parse_transcript;
    let example = r#"{"type":"item.completed","item":{"type":"agent_message","text":"Reviewed"}}
{"type":"turn.completed","usage":{"input_tokens":20,"output_tokens":0}}"#;
    let t = parse_transcript(example);
    assert_eq!(t.body.trim(), "Reviewed");
    assert_eq!(t.input, Some(20));
    assert_eq!(t.output, Some(0));
    assert_eq!(t.cost, None);
    let t = parse_transcript(r#"{"result":"OK","total_cost_usd":0.09}"#);
    assert_eq!(t.cost, Some(0.09));
}

#[test]
fn semantic_hints_match_renames_and_cross_file_moves() {
    use nicegit_core::mission::{changes, symbols};
    let hints = symbols("-fn load(id: usize) {\n+fn fetch(id: usize) {\n");
    assert!(hints.iter().any(|s| s.contains("rename")));
    let (repo, _) = repo_with_commit();
    let p = repo.path();
    commit_in(p, "src.rs", b"pub fn ping() {}\n", "New symbol");
    write_file(p, "src.rs", b"");
    write_file(p, "api.rs", b"pub fn ping() {}\n");
    let diff = changes(p).unwrap();
    assert_eq!(diff.iter().filter(|f| f.symbols.iter().any(|s| s.contains("Possible move"))).count(), 2);
}

// MARK: Record hardening

/// A folder that looks like a linked worktree: a `.git` pointer to `admin`.
fn fake_worktree(parent: &Path, admin: &Path) -> PathBuf {
    let worktree = parent.join("fake");
    fs::create_dir_all(&worktree).expect("create fake worktree");
    fs::write(worktree.join(".git"), format!("gitdir: {}\n", admin.display())).expect("write pointer");
    worktree
}

#[test]
fn record_in_a_misplaced_admin_folder_is_ignored() {
    let parent = tempfile::tempdir().expect("create parent");
    // Has a record and a `commondir`, but is not under a `worktrees` folder.
    let admin = parent.path().join("elsewhere");
    fs::create_dir_all(&admin).unwrap();
    fs::write(admin.join(RECORD_FILE), sample_task("main", "abc").to_json()).unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    let worktree = fake_worktree(parent.path(), &admin);
    assert_eq!(read_record(&worktree), None);
}

#[test]
fn record_without_commondir_is_ignored() {
    let parent = tempfile::tempdir().expect("create parent");
    let admin = parent.path().join("repo").join(".git").join("worktrees").join("w");
    fs::create_dir_all(&admin).unwrap();
    fs::write(admin.join(RECORD_FILE), sample_task("main", "abc").to_json()).unwrap();
    let worktree = fake_worktree(parent.path(), &admin);
    assert_eq!(read_record(&worktree), None);
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    assert!(read_record(&worktree).is_some());
}

#[test]
fn oversized_record_and_pointer_are_ignored() {
    let parent = tempfile::tempdir().expect("create parent");
    let admin = parent.path().join("repo").join(".git").join("worktrees").join("big");
    fs::create_dir_all(&admin).unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    let json = sample_task("main", "abc").to_json();
    let padded = format!("{json}{}", " ".repeat(256 * 1024));
    fs::write(admin.join(RECORD_FILE), padded).unwrap();
    let worktree = fake_worktree(parent.path(), &admin);
    assert_eq!(read_record(&worktree), None, "a record over 256 KiB must be ignored");

    let big_pointer = parent.path().join("pointer");
    fs::create_dir_all(&big_pointer).unwrap();
    fs::write(big_pointer.join(".git"), format!("gitdir: {}{}\n", admin.display(), " ".repeat(5000))).unwrap();
    assert_eq!(read_record(&big_pointer), None, "a pointer over 4 KiB must be ignored");
}

#[test]
fn valid_session_ids_are_short_safe_tokens() {
    use nicegit_core::agents::valid_session_id;
    assert!(valid_session_id("abc-123"));
    assert!(valid_session_id("0"));
    assert!(!valid_session_id(""));
    assert!(!valid_session_id("-x"));
    assert!(!valid_session_id("a b"));
    assert!(!valid_session_id("a;rm"));
    assert!(!valid_session_id(&"a".repeat(65)));
    assert!(valid_session_id(&"a".repeat(64)));
}

#[test]
fn change_totals_counts_a_commit_range_and_ignores_renames() {
    let (repo, base) = repo_with_commit();
    write_file(repo.path(), "a.txt", b"one\ntwo\n");
    git(repo.path(), &["mv", "a.txt", "b.txt"]);
    git(repo.path(), &["commit", "--quiet", "-m", "rename"]);
    let head = git(repo.path(), &["rev-parse", "HEAD"]).trim().to_string();
    let totals = client().change_totals(&base, &head, repo.path()).expect("totals");
    assert_eq!(totals.files, 2);
    assert_eq!(totals.insertions, 1, "only the staged rename is committed");
    assert_eq!(totals.deletions, 1);
}
