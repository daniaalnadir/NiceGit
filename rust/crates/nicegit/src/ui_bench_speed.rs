//! What a person waits for, measured headless with real Git: switching between twenty open
//! repositories, and committing thousands of staged files. Each time runs from the call to the
//! first frame that shows the result. The tests are ignored by default. Run them with:
//!
//! ```text
//! cargo test -p nicegit --release ui_bench_speed -- --ignored --nocapture --test-threads 1
//! ```
//!
//! NICEGIT_TIMING=1 also prints how long Git took inside each step.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui_kittest::Harness;

use crate::app::{NiceGitApp, Repo};
use crate::ui_tests::{arm_watchdog, idle, loaded, open, repository};

/// Open repositories switched between.
const REPOSITORIES: usize = 20;
/// Files staged for the commit.
const STAGED: usize = 5000;

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn summary(name: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    let worst = times[times.len() - 1];
    eprintln!("{name}: median {median:.1} ms, worst {worst:.1} ms over {} runs", times.len());
}

/// A repository with `commits` commits of a few files each, made by the benchmark script when
/// bash is available, so the history is a realistic size.
fn repository_with_history(folder: &Path, commits: usize) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/benchmark-repository.sh");
    let status = std::process::Command::new("bash")
        .arg(script)
        .arg(folder)
        .args([commits.to_string(), "20".into(), "500".into()])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("bash runs the benchmark script");
    assert!(status.success(), "the benchmark script made {}", folder.display());
}

/// Runs frames until the active repository shows a snapshot, returning the time from `start`.
fn until_shown(harness: &mut Harness<'static, NiceGitApp>, index: usize, start: Instant) -> Duration {
    loop {
        harness.step();
        let state = harness.state();
        if state.active == index && state.repo().is_some_and(|repo| repo.snapshot.is_some()) {
            return start.elapsed();
        }
        assert!(start.elapsed() < Duration::from_secs(30), "repository {index} was never shown");
    }
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn switching_between_twenty_repositories() {
    arm_watchdog();
    let folder = tempfile::tempdir().unwrap();
    let paths: Vec<PathBuf> = (0..REPOSITORIES).map(|n| folder.path().join(format!("repo{n:02}"))).collect();
    std::thread::scope(|scope| {
        for path in &paths {
            scope.spawn(|| repository_with_history(path, 2000));
        }
    });
    let mut harness = open(&paths[0]);
    loaded(&mut harness);
    harness.state_mut().repos.extend(paths[1..].iter().cloned().map(Repo::new));
    idle(&mut harness);
    // Give background work started by opening the tabs time to finish, as a person would before
    // reaching for the next tab.
    let settle = Instant::now();
    while settle.elapsed() < Duration::from_secs(3) {
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut first = Vec::new();
    for index in 1..REPOSITORIES {
        let start = Instant::now();
        harness.state_mut().switch_to(index);
        first.push(milliseconds(until_shown(&mut harness, index, start)));
        idle(&mut harness);
    }
    // A second round, back through every tab once each has been seen.
    let mut again = Vec::new();
    for index in (0..REPOSITORIES).rev() {
        let start = Instant::now();
        harness.state_mut().switch_to(index);
        again.push(milliseconds(until_shown(&mut harness, index, start)));
        idle(&mut harness);
    }
    eprintln!();
    summary("Switch to a repository not yet visited", first);
    summary("Switch back to a visited repository", again);
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn committing_thousands_of_staged_files() {
    let mut times = Vec::new();
    for run in 0..3 {
        let dir = repository();
        let path = dir.path();
        std::fs::create_dir_all(path.join("many")).unwrap();
        for n in 0..STAGED {
            std::fs::write(path.join(format!("many/f{n:05}.txt")), format!("file {n} of run {run}\n")).unwrap();
        }
        let mut harness = open(path);
        loaded(&mut harness);
        idle(&mut harness);
        // Staged through NiceGit, as a person would, so the work NiceGit does after staging counts.
        harness.state_mut().act_index("Stage all", |client, path| client.stage_all(path).map(|_| None));
        idle(&mut harness);
        let before = harness.state().snapshot().and_then(|s| s.head_hash.clone());
        harness.state_mut().repo_mut().unwrap().draft.summary = "Add many files".into();
        let start = Instant::now();
        harness.state_mut().commit();
        // Frames run back to back, as the app draws when the worker wakes it, so no test pause is
        // counted.
        loop {
            harness.step();
            let state = harness.state();
            if state.busy.is_none() && state.snapshot().is_some_and(|s| s.head_hash != before && s.status.is_empty()) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "the commit was never shown");
        }
        times.push(milliseconds(start.elapsed()));
        let frames = Instant::now();
        for _ in 0..20 {
            harness.step();
        }
        eprintln!("frame after the commit: {:.1} ms", milliseconds(frames.elapsed()) / 20.0);
    }
    eprintln!();
    summary(&format!("Commit {STAGED} staged files, until shown"), times);
}

/// Measure the first idle frame with the expected snapshot, after confirmation.
/// No display, input delay, network fetch, or assertion subprocess is timed.
#[cfg(unix)]
#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn everyday_operations() {
    use crate::ui_tests::git;
    use nicegit_core::{Snapshot, StashOptions};

    type App = Harness<'static, NiceGitApp>;
    fn measure(h: &mut App, round: usize, name: &str, action: impl FnOnce(&mut NiceGitApp), done: impl Fn(&Snapshot) -> bool) {
        let start = Instant::now();
        action(h.state_mut());
        loop {
            h.step();
            let state = h.state();
            if state.busy.is_none() && state.repo().is_some_and(|r| !r.loading) && state.snapshot().is_some_and(&done) {
                eprintln!("sample,{round},{name},{:.1}", milliseconds(start.elapsed()));
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "{name} failed: {:?}", state.notice.as_ref().map(|n| &n.text));
        }
    }
    fn staged(s: &Snapshot) -> usize {
        s.status.iter().filter(|f| f.is_staged()).count()
    }

    let root = tempfile::tempdir().unwrap();
    let seed = root.path().join("seed");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/benchmark-repository.sh");
    assert!(std::process::Command::new("bash")
        .arg(script)
        .arg(&seed)
        .env("NICEGIT_BENCH_IDENTITY", "configured")
        .status()
        .unwrap()
        .success());
    let initial = git(&seed, &["rev-parse", "HEAD"]);
    for round in 0..=9 {
        let copy = tempfile::tempdir().unwrap();
        let path = copy.path().join("repo");
        assert!(std::process::Command::new("cp").arg("-R").arg(&seed).arg(&path).status().unwrap().success());
        let start = Instant::now();
        let mut h = open(&path);
        let elapsed = until_shown(&mut h, 0, start);
        assert_eq!(h.state().snapshot().unwrap().status.len(), 270);
        eprintln!("sample,{round},open,{:.1}", milliseconds(elapsed));
        idle(&mut h);
        measure(
            &mut h,
            round,
            "refresh",
            |a| {
                a.load(true);
                assert!(a.repo().unwrap().loading);
            },
            |s| s.status.len() == 270 && staged(s) == 20,
        );
        measure(
            &mut h,
            round,
            "unstage",
            |a| a.act_index("Unstage all", |g, p| g.unstage_all(p).map(|_| None)),
            |s| staged(s) == 0 && s.status.len() == 270,
        );
        let opts = StashOptions { include_untracked: true, ..Default::default() };
        measure(
            &mut h,
            round,
            "stash",
            |a| a.act("Stash", move |g, p| g.save_stash("Benchmark", opts, p).map(|_| None)),
            |s| s.status.is_empty() && s.stashes.len() == 1,
        );
        let stash = h.state().snapshot().unwrap().stashes[0].clone();
        measure(
            &mut h,
            round,
            "pop",
            |a| a.act("Pop stash", move |g, p| g.pop_stash(&stash, p).map(|_| None)),
            |s| s.stashes.is_empty() && s.status.len() == 270,
        );
        measure(&mut h, round, "stage", |a| a.act_index("Stage all", |g, p| g.stage_all(p).map(|_| None)), |s| staged(s) == 270);
        let tree = git(&path, &["write-tree"]);
        h.state_mut().repo_mut().unwrap().draft.summary = "Record benchmark changes".into();
        measure(&mut h, round, "commit", NiceGitApp::commit, |s| {
            s.status.is_empty() && s.head_hash.as_ref().is_some_and(|id| id != &initial)
        });
        let committed = git(&path, &["rev-parse", "HEAD"]);
        assert_eq!(git(&path, &["rev-parse", "HEAD^{tree}"]), tree);
        measure(&mut h, round, "undo", NiceGitApp::undo, |s| s.head_hash.as_ref() == Some(&initial) && staged(s) == 270);
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), initial);
        assert_eq!(git(&path, &["write-tree"]), tree);
        measure(&mut h, round, "redo", NiceGitApp::redo, |s| s.head_hash.as_ref() == Some(&committed) && s.status.is_empty());
        assert_eq!(git(&path, &["rev-parse", "HEAD"]), committed);
        assert!(git(&path, &["status", "--porcelain"]).is_empty());
        for (metric, target) in [("checkout", "feature/001"), ("return", "main")] {
            let branch = h.state().snapshot().unwrap().branches.iter().find(|b| !b.is_remote && b.name == target).unwrap().clone();
            measure(&mut h, round, metric, |a| a.checkout(branch), |s| s.current_branch == target && s.status.is_empty());
            assert_eq!(git(&path, &["branch", "--show-current"]), target);
        }
        measure(
            &mut h,
            round,
            "tag",
            |a| a.act("Create tag", move |g, p| g.create_tag("bench-tag", &committed, None, false, p).map(|_| None)),
            |s| s.tag_tips.contains_key("bench-tag"),
        );
        std::fs::write(path.join("one.txt"), "one change\n").unwrap();
        h.state_mut().load(true);
        idle(&mut h);
        measure(&mut h, round, "stage_one", |a| a.act_index("Stage", |g, p| g.stage("one.txt", p).map(|_| None)), |s| staged(s) == 1);
        h.state_mut().repo_mut().unwrap().draft.summary = "Add one file".into();
        measure(&mut h, round, "commit_one", NiceGitApp::commit, |s| {
            s.status.is_empty() && s.commits.first().is_some_and(|c| c.subject == "Add one file")
        });
        assert_eq!(git(&path, &["show", "HEAD:one.txt"]), "one change");
    }
}
