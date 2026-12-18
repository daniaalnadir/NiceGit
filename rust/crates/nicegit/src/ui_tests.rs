//! Interface tests: they drive the real app through egui_kittest, finding widgets by their
//! accessible labels and clicking and typing as a person would, against temporary repositories.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

use crate::app::NiceGitApp;

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let output =
        Command::new("git").args(args).current_dir(dir).env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").output().expect("run git");
    assert!(output.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A temporary folder for a test. On Windows it is left for the runner to discard: deleting
/// it as the test ends can block indefinitely while the app's file watcher and finished Git
/// processes are still releasing their handles, which once held a CI job until it timed out.
pub(crate) fn temp_dir() -> tempfile::TempDir {
    #[allow(unused_mut)]
    let mut dir = tempfile::tempdir().expect("temporary folder");
    #[cfg(windows)]
    dir.disable_cleanup(true);
    dir
}

/// A repository with two commits on main, a `feature` branch, and local-only configuration.
pub(crate) fn repository() -> tempfile::TempDir {
    let dir = temp_dir();
    let path = dir.path();
    git(path, &["init", "-q", "-b", "main"]);
    for (key, value) in
        [("user.name", "Test"), ("user.email", "test@example.invalid"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(path, &["config", key, value]);
    }
    std::fs::write(path.join("notes.txt"), "first\n").unwrap();
    git(path, &["add", "notes.txt"]);
    git(path, &["commit", "-q", "-m", "Start the notes"]);
    git(path, &["branch", "feature"]);
    std::fs::write(path.join("notes.txt"), "first\nsecond\n").unwrap();
    git(path, &["commit", "-qam", "Add a second line"]);
    dir
}

/// Stops the test run if one test thread runs for minutes, naming it, so a frame stuck in a
/// blocked call fails quickly instead of holding CI until its job times out.
struct Watchdog(std::sync::Arc<std::sync::atomic::AtomicBool>, std::sync::Arc<std::sync::Mutex<String>>);

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

thread_local! {
    static WATCHDOG: std::cell::RefCell<Option<Watchdog>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn arm_watchdog() {
    WATCHDOG.with(|watchdog| {
        if watchdog.borrow().is_some() {
            return;
        }
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = done.clone();
        let progress = std::sync::Arc::new(std::sync::Mutex::new(String::from("opening the app")));
        let last = progress.clone();
        let name = std::thread::current().name().unwrap_or("an interface test").to_string();
        std::thread::spawn(move || {
            let start = Instant::now();
            while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                if start.elapsed() > Duration::from_secs(180) {
                    let last = last.lock().map(|text| text.clone()).unwrap_or_default();
                    // Written to stderr directly: the test harness captures eprintln output.
                    use std::io::Write;
                    let _ = writeln!(std::io::stderr(), "{name} has been stuck for three minutes, last {last}; stopping the test run");
                    print_all_thread_stacks();
                    std::process::exit(101);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        *watchdog.borrow_mut() = Some(Watchdog(done, progress));
    });
}

/// On Windows, prints every thread's stack with the debugger the CI image ships, so a hang
/// shows which call blocked.
fn print_all_thread_stacks() {
    #[cfg(windows)]
    {
        let debugger = r"C:\Program Files (x86)\Windows Kits\10\Debuggers\x64\cdb.exe";
        if Path::new(debugger).exists() {
            let _ = Command::new(debugger).args(["-p", &std::process::id().to_string(), "-c", ".symfix; .reload; ~*kc 60; qd"]).status();
        }
    }
}

/// Records what the test is doing, for the watchdog to report if it stalls.
fn note_progress(text: impl FnOnce() -> String) {
    WATCHDOG.with(|watchdog| {
        if let Some(Watchdog(_, progress)) = watchdog.borrow().as_ref() {
            if let Ok(mut slot) = progress.lock() {
                *slot = text();
            }
        }
    });
}

pub(crate) fn open(path: &Path) -> Harness<'static, NiceGitApp> {
    arm_watchdog();
    let path: PathBuf = path.to_path_buf();
    Harness::builder().with_size(egui::vec2(1440.0, 900.0)).build_eframe(move |cc| {
        let mut app = NiceGitApp::new(cc, Some(path));
        // A fetch starting on its own would make tests depend on timing; the tests of
        // background fetching turn it on themselves.
        app.settings.auto_fetch_minutes = 0;
        app
    })
}

/// How long a test waits for the app before failing. The Windows CI runner is several times slower
/// than a developer machine, so it gets three times the time.
pub(crate) fn test_timeout() -> Duration {
    if cfg!(windows) {
        Duration::from_secs(90)
    } else {
        Duration::from_secs(30)
    }
}

/// Runs frames until `done` holds, failing after a generous timeout.
pub(crate) fn wait(harness: &mut Harness<'static, NiceGitApp>, what: &str, done: impl Fn(&Harness<'static, NiceGitApp>) -> bool) {
    let start = Instant::now();
    let mut frames = 0;
    loop {
        frames += 1;
        note_progress(|| {
            let busy = harness.state().busy.clone();
            format!("waiting for {what}: frame {frames}, {:.1}s in, busy {busy:?}", start.elapsed().as_secs_f32())
        });
        harness.step();
        if done(harness) {
            // A window or menu that just appeared spends its first frames measuring itself and
            // ignores clicks, so let it settle before the test acts on it.
            harness.run_steps(3);
            note_progress(|| format!("finished waiting for {what}"));
            return;
        }
        if start.elapsed() >= test_timeout() {
            let state = harness.state();
            let notice = state.notice.as_ref().map(|notice| notice.text.clone());
            panic!("timed out waiting for {what} (busy {:?}, notice {notice:?})", state.busy);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Clicks with `click` every few frames until `done` holds, for buttons that stay disabled while
/// the app is busy, or that are redrawn while loading. Fails after the same limit as `wait`.
pub(crate) fn click_until(
    harness: &mut Harness<'static, NiceGitApp>,
    what: &str,
    click: impl Fn(&Harness<'static, NiceGitApp>),
    done: impl Fn(&Harness<'static, NiceGitApp>) -> bool,
) {
    let start = Instant::now();
    while !done(harness) {
        click(harness);
        harness.run_steps(5);
        assert!(start.elapsed() < test_timeout(), "timed out waiting for {what}");
    }
}

pub(crate) fn loaded(harness: &mut Harness<'static, NiceGitApp>) {
    wait(harness, "the repository to load", |h| h.state().snapshot().is_some() && h.state().busy.is_none());
}

pub(crate) fn idle(harness: &mut Harness<'static, NiceGitApp>) {
    wait(harness, "the action to finish", |h| h.state().busy.is_none() && h.state().repo().is_some_and(|r| !r.loading));
}

/// New menus and popups spend their first frame measuring themselves, disabled.
pub(crate) fn settle(harness: &mut Harness<'static, NiceGitApp>) {
    note_progress(|| "settling frames".into());
    harness.run_steps(3);
}

/// Waits until the selected commit's details and file list have loaded, and the file row labelled
/// `label` has stopped moving. The details load in the background and push the file list down
/// when they arrive, so a click on the row before then misses it.
pub(crate) fn wait_for_commit_file(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    wait(harness, "the commit's details and files", |h| {
        h.state().repo().is_some_and(|r| !r.commit_files.is_empty() && r.details.as_ref().is_some_and(|task| task.peek().is_some()))
    });
    let last = std::cell::Cell::new(None::<egui::Rect>);
    let still = std::cell::Cell::new(0u32);
    wait(harness, &format!("the row \"{label}\" to stop moving"), |h| {
        let now = h.query_by_label(label).map(|node| node.rect());
        still.set(if now.is_some() && now == last.get() { still.get() + 1 } else { 0 });
        last.set(now);
        still.get() >= 3
    });
}

/// Clicks a toolbar button by its name; every button is always on the toolbar.
pub(crate) fn toolbar_button(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    settle(harness);
    harness.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
    harness.step();
}

pub(crate) fn has_label(harness: &Harness<'static, NiceGitApp>, label: &str) -> bool {
    harness.query_all_by_label_contains(label).next().is_some()
}

#[test]
fn stage_commit_and_undo_through_the_interface() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "first\nsecond\nthird\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("Stage All Changes").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["diff", "--cached", "--name-only"]), "notes.txt");

    let summary = harness.get_by_label("Commit summary");
    summary.focus();
    harness.step();
    harness.get_by_label("Commit summary").type_text("Add a third line");
    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["log", "-1", "--format=%s"]), "Add a third line");

    // Undo asks first, then moves the branch back and keeps the change staged.
    toolbar_button(&mut harness, "Undo");
    wait(&mut harness, "the undo confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Undo").last().expect("confirm button").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["log", "-1", "--format=%s"]), "Add a second line");
    assert_eq!(git(repo.path(), &["diff", "--cached", "--name-only"]), "notes.txt");

    // Redo puts the commit back.
    toolbar_button(&mut harness, "Redo");
    wait(&mut harness, "the redo confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Redo").last().expect("confirm button").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["log", "-1", "--format=%s"]), "Add a third line");
}

#[test]
fn discard_asks_first_and_can_be_undone() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    harness.get_by_label(&format!("{}  Discard changes…", egui_phosphor::regular::TRASH)).click();
    wait(&mut harness, "the discard confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Discard").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(), "first\nsecond\n");

    harness.get_by_label_contains("Undo discard").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(), "changed\n");
}

#[test]
fn check_out_a_branch_from_its_menu() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Check out").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["branch", "--show-current"]), "feature");
    assert_eq!(harness.state().snapshot().map(|s| s.current_branch.clone()).as_deref(), Some("feature"));
}

#[test]
fn command_palette_runs_a_command() {
    let repo = repository();
    std::fs::write(repo.path().join("extra.txt"), "new\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("stage all".into()));
    harness.step();
    harness.key_press(Key::Enter);
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["diff", "--cached", "--name-only"]), "extra.txt");
}

#[test]
fn every_repository_tool_opens_from_the_menu() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let name = repo.path().file_name().unwrap().to_string_lossy().into_owned();
    let items = [
        ("Repository settings", "Repository Settings"),
        ("Stashes", "Stashes"),
        ("Search history", "Search commits"),
        ("Search file contents", "Find in working files"),
        ("Recover lost work", "Recover Lost Work"),
        ("Clean up branches", "Clean Up Branches"),
        ("Bisect", "Bisect"),
        ("Worktrees", "Worktrees"),
        ("Submodules", "Submodules"),
        ("GitFlow", "GitFlow"),
        ("Git LFS", "Git LFS"),
    ];
    for (item, title) in items {
        let before = harness.state().tools.len();
        let picker = format!("{name} {}", egui_phosphor::regular::CARET_DOWN);
        harness.get_all_by_label(&picker).next().expect("repository picker").click();
        settle(&mut harness);
        harness.get_by_label_contains(item).click();
        wait(&mut harness, item, |h| h.state().tools.len() > before || h.state().tools.iter().any(|t| t.title() == title));
        assert!(
            harness.state().tools.iter().any(|t| t.title() == title),
            "{item} opened {:?}",
            harness.state().tools.iter().map(|t| t.title()).collect::<Vec<_>>()
        );
        // Let the window load and draw a few frames without panicking, then close it.
        for _ in 0..5 {
            harness.step();
            std::thread::sleep(Duration::from_millis(20));
        }
        harness.state_mut().tools.clear();
        settle(&mut harness);
    }
}

#[test]
fn stash_window_saves_selected_changes() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label_contains("Manage stashes").click();
    wait(&mut harness, "the stash window", |h| h.state().tools.iter().any(|t| t.id() == "stashes"));
    harness.get_by_label_contains("Stash changes").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["stash", "list"]).lines().count(), 1, "one stash was made");
    assert_eq!(git(repo.path(), &["stash", "show", "--name-only", "stash@{0}"]), "notes.txt", "it holds the changed file");
    assert_eq!(git(repo.path(), &["show", "stash@{0}:notes.txt"]), "changed", "it holds the changed contents");
    assert_eq!(std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(), "first\nsecond\n");
}

#[cfg(unix)]
#[test]
fn terminal_panel_opens_and_hides() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    toolbar_button(&mut harness, "Terminal");
    assert!(harness.state().terminal.is_some());
    harness.key_press_modifiers(Modifiers::CTRL, Key::Backtick);
    harness.step();
    assert!(harness.state().terminal.is_none());
}

#[test]
fn revert_and_edit_message_from_the_graph() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Revert").click();
    wait(&mut harness, "the revert confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Revert").click();
    idle(&mut harness);
    assert!(git(repo.path(), &["log", "-1", "--format=%s"]).starts_with("Revert"));
    assert_eq!(std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(), "first\n");

    // The new HEAD's message can be edited from its menu.
    let subject = git(repo.path(), &["log", "-1", "--format=%s"]);
    harness.get_by_label(&subject).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Edit message").click();
    wait(&mut harness, "the message editor", |h| matches!(h.state().dialog, Some(crate::ui::dialogs::Dialog::EditMessage { .. })));
    if let Some(crate::ui::dialogs::Dialog::EditMessage { message, .. }) = harness.state_mut().dialog.as_mut() {
        *message = "Take the second line back out".into();
    }
    harness.step();
    harness.get_by_label("Save message").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["log", "-1", "--format=%s"]), "Take the second line back out");
}

#[test]
fn create_a_branch_from_the_toolbar() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    settle(&mut harness);

    toolbar_button(&mut harness, "Branch");
    wait(&mut harness, "the new branch dialog", |h| h.state().dialog.is_some());
    harness.event(egui::Event::Text("topic/ui-test".into()));
    harness.step();
    harness.get_by_label("OK").click();
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["branch", "--show-current"]), "topic/ui-test");
}

#[test]
fn resolve_a_merge_conflict_in_the_editor() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    std::fs::write(path.join("notes.txt"), "first\nfrom feature\n").unwrap();
    git(path, &["commit", "-qam", "Change notes on feature"]);
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);

    // Merge from the branch menu; Git stops with a conflict.
    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(&mut harness, "the merge confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Merge").click();
    idle(&mut harness);
    assert_eq!(harness.state().snapshot().and_then(|s| s.operation), Some(nicegit_core::Operation::Merge));
    // The disabled commit button says what stands in the way.
    assert!(harness.query_by_label_contains("Resolve 1 conflict to commit").is_some(), "the commit button names the conflict");

    // Open the conflict editor from the banner and keep the current version.
    harness.get_by_label_contains("  notes.txt").click();
    wait(&mut harness, "the conflict editor", |h| h.state().tools.iter().any(|t| t.id().starts_with("conflict:")));
    wait(&mut harness, "the conflict to load", |h| h.query_all_by_label_contains("Take current").next().is_some());
    // Wait until the window has finished sizing itself, so the button stays where it was found.
    let mut last = harness.get_by_label_contains("Take current").rect();
    for _ in 0..30 {
        harness.step();
        let now = harness.get_by_label_contains("Take current").rect();
        if now == last {
            break;
        }
        last = now;
    }
    let take = harness.get_by_label_contains("Take current").rect();
    assert!(take.max.y <= 900.0, "the conflict window's buttons fit on screen: {take:?}");
    harness.get_by_label_contains("Take current").click();
    settle(&mut harness);

    harness.get_by_label("Take version").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\n");
    assert!(git(path, &["diff", "--name-only", "--diff-filter=U"]).is_empty());

    // Continue the merge from the banner.
    harness.state_mut().tools.clear();
    settle(&mut harness);
    harness.get_by_label("Continue").click();
    idle(&mut harness);
    assert!(harness.state().snapshot().is_some_and(|s| s.operation.is_none()));
    assert_eq!(git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count(), 3, "a merge commit");
}

#[test]
fn restore_a_file_from_the_commit_inspector() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click();
    wait_for_commit_file(&mut harness, "notes.txt");
    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Restore version before this commit").click();
    wait(&mut harness, "the restore confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Restore").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(repo.path().join("notes.txt")).unwrap(), "first\n");
    assert_eq!(git(repo.path(), &["diff", "--cached", "--name-only"]), "notes.txt");
}

#[test]
fn arrow_keys_move_through_the_graph_and_escape_clears() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let parent = git(repo.path(), &["rev-parse", "HEAD~1"]);
    let selected = |h: &Harness<'static, NiceGitApp>| match h.state().repo().map(|r| r.selection.clone()) {
        Some(crate::app::Selection::Commit { hash, .. }) => Some(hash),
        _ => None,
    };

    harness.key_press(Key::ArrowDown);
    harness.step();
    assert_eq!(selected(&harness), Some(head));
    harness.key_press(Key::ArrowDown);
    harness.step();
    assert_eq!(selected(&harness), Some(parent));
    harness.key_press(Key::Escape);
    harness.step();
    assert_eq!(selected(&harness), None);
}

/// The hash of the commit whose row is selected, or None when a file or the working tree is.
fn selected_commit(harness: &Harness<'static, NiceGitApp>) -> Option<String> {
    match harness.state().repo().map(|r| r.selection.clone()) {
        Some(crate::app::Selection::Commit { hash, .. }) => Some(hash),
        _ => None,
    }
}

#[test]
fn go_to_head_selects_the_checkout_commit_from_anywhere() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let parent = git(repo.path(), &["rev-parse", "HEAD~1"]);

    harness.state_mut().select_commit(parent.clone());
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(parent));
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::H);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(head));
}

#[test]
fn go_to_head_skips_the_working_tree_row_when_dirty() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(harness.state().repo().is_some_and(|r| r.dirty()), "the working tree has a row");
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let parent = git(repo.path(), &["rev-parse", "HEAD~1"]);

    harness.state_mut().select_commit(parent);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::H);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(head), "the commit, not the working tree row");
}

#[test]
fn home_and_end_select_the_newest_and_oldest_loaded_commits() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let parent = git(repo.path(), &["rev-parse", "HEAD~1"]);

    harness.key_press(Key::End);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(parent.clone()), "the oldest loaded commit");
    harness.key_press(Key::Home);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(head), "the newest loaded commit");
    harness.key_press(Key::End);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(parent));
}

#[test]
fn home_selects_the_working_tree_row_when_it_has_changes_as_up_does() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let parent = git(repo.path(), &["rev-parse", "HEAD~1"]);

    harness.key_press(Key::End);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(parent), "the oldest loaded commit");
    harness.key_press(Key::Home);
    settle(&mut harness);
    assert!(
        matches!(harness.state().repo().map(|r| &r.selection), Some(crate::app::Selection::WorkingTree)),
        "Home reaches the working tree row at the top, as Up does"
    );
}

#[test]
fn palette_go_to_upstream_selects_the_upstream_tip() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/acme/app.git"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    git(path, &["branch", "--set-upstream-to=origin/main", "main"]);
    let parent = git(path, &["rev-parse", "HEAD~1"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("go to upstream".into()));
    wait(&mut harness, "the go to upstream command", |h| h.query_all_by_label_contains("Go to upstream").next().is_some());
    harness.key_press(Key::Enter);
    idle(&mut harness);
    settle(&mut harness);
    assert_eq!(selected_commit(&harness), Some(parent));
    assert!(harness.state().notice.is_none(), "no notice when the upstream is loaded");
}

#[test]
fn palette_go_to_upstream_is_disabled_without_an_upstream() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("go to upstream".into()));
    wait(&mut harness, "the go to upstream command", |h| h.query_all_by_label_contains("Go to upstream").next().is_some());
    harness.key_press(Key::Enter);
    settle(&mut harness);
    // A disabled command cannot be chosen, so the palette stays open and nothing is selected.
    assert!(harness.state().palette.is_some(), "the disabled command did not run");
    assert_eq!(selected_commit(&harness), None);
}

#[test]
fn go_to_upstream_says_when_its_commit_is_not_loaded() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/acme/app.git"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    git(path, &["branch", "--set-upstream-to=origin/main", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    // Only the newest commit is loaded, so the upstream's older commit is left out of the history.
    if let Some(repo) = harness.state_mut().repo_mut() {
        repo.history_limit = 1;
    }
    harness.key_press_modifiers(Modifiers::COMMAND, Key::R);
    idle(&mut harness);
    wait(&mut harness, "the shortened history", |h| h.state().snapshot().is_some_and(|s| s.commits.len() == 1));

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("go to upstream".into()));
    wait(&mut harness, "the go to upstream command", |h| h.query_all_by_label_contains("Go to upstream").next().is_some());
    harness.key_press(Key::Enter);
    wait(&mut harness, "the notice", |h| {
        h.state().notice.as_ref().is_some_and(|n| n.text.starts_with("origin/main's latest commit isn't in the loaded history."))
    });
    assert_eq!(selected_commit(&harness), None, "the commit is not selected");
}

/// The smallest window the app allows still lays out every panel; debug builds check widths.
#[test]
fn smallest_window_lays_out_every_panel() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let path = repo.path().to_path_buf();
    let mut harness = Harness::builder().with_size(egui::vec2(900.0, 560.0)).build_eframe(move |cc| NiceGitApp::new(cc, Some(path)));
    loaded(&mut harness);
    harness.state_mut().select_working_tree();
    settle(&mut harness);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    harness.state_mut().select_commit(head);
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    settle(&mut harness);
    harness.key_press(Key::Escape);
    harness.state_mut().show_settings = true;
    settle(&mut harness);
    let ctx = harness.ctx.clone();
    harness.state_mut().toggle_terminal(&ctx);
    settle(&mut harness);
}

/// Types into the text field with this accessible label.
pub(crate) fn type_into(harness: &mut Harness<'static, NiceGitApp>, label: &str, text: &str) {
    note_progress(|| format!("typing into {label}"));
    let role = egui::accesskit::Role::TextInput;
    harness.get_by_role_and_label(role, label).focus();
    harness.step();
    harness.get_by_role_and_label(role, label).type_text(text);
    harness.step();
}

/// Replaces the text of the field with this accessible label, for a field that is already filled.
pub(crate) fn replace_text(harness: &mut Harness<'static, NiceGitApp>, label: &str, text: &str) {
    note_progress(|| format!("replacing the text of {label}"));
    let role = egui::accesskit::Role::TextInput;
    harness.get_by_role_and_label(role, label).focus();
    harness.step();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.step();
    harness.get_by_role_and_label(role, label).type_text(text);
    harness.step();
}

/// Whether a control whose label contains `label` is on screen and enabled.
pub(crate) fn enabled(harness: &Harness<'static, NiceGitApp>, label: &str) -> bool {
    harness.query_all_by_label_contains(label).next().is_some_and(|node| !format!("{node:?}").contains("disabled: true"))
}

/// Opens a Repository menu item from the toolbar's repository picker.
pub(crate) fn repository_menu(harness: &mut Harness<'static, NiceGitApp>, name: &str, item: &str) {
    let picker = format!("{name} {}", egui_phosphor::regular::CARET_DOWN);
    harness.get_all_by_label(&picker).next().expect("repository picker").click();
    settle(harness);
    harness.get_by_label_contains(item).click();
    settle(harness);
}

pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn clone_a_repository_through_its_dialog() {
    let source = repository();
    let target_parent = temp_dir();
    let destination = target_parent.path().join("cloned");
    let mut harness = open(source.path());
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(source.path()), "Clone repository");
    wait(&mut harness, "the clone dialog", |h| h.state().dialog.is_some());
    type_into(&mut harness, "Repository URL or local path", &source.path().display().to_string());
    type_into(&mut harness, "Destination folder", &destination.display().to_string());
    harness.get_by_label("OK").click();
    wait(&mut harness, "the clone to open", |h| {
        h.state().repo().is_some_and(|r| r.snapshot.as_ref().is_some_and(|s| s.name == "cloned")) && h.state().busy.is_none()
    });
    assert_eq!(git(&destination, &["log", "-1", "--format=%s"]), "Add a second line");
    assert_eq!(harness.state().repos.len(), 2, "the clone opens in a new tab");
}

#[test]
fn create_a_repository_through_its_dialog() {
    let source = repository();
    let parent = temp_dir();
    let folder = parent.path().join("notes");
    let mut harness = open(source.path());
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(source.path()), "New repository");
    wait(&mut harness, "the new repository dialog", |h| h.state().dialog.is_some());
    type_into(&mut harness, "Folder", &folder.display().to_string());
    // The branch starts as Git's default; the test replaces it with its own name.
    let role = egui::accesskit::Role::TextInput;
    harness.get_by_role_and_label(role, "Initial branch").focus();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.get_by_role_and_label(role, "Initial branch").type_text("trunk");
    harness.step();
    // The first commit needs a Git identity, which a new repository's own settings cannot
    // provide yet; the core tests cover it, so the window is tested without one.
    harness.get_by_label("Make a first commit").click();
    harness.step();
    harness.get_by_label("Create").click();
    wait(&mut harness, "the new repository to open", |h| {
        h.state().repo().and_then(|r| r.snapshot.as_ref()).is_some_and(|s| s.current_branch == "trunk") && h.state().busy.is_none()
    });

    assert_eq!(git(&folder, &["symbolic-ref", "HEAD"]), "refs/heads/trunk");
    assert_eq!(std::fs::read_to_string(folder.join("README.md")).unwrap(), "# notes\n");
    assert!(git(&folder, &["status", "--porcelain"]).contains("?? README.md"), "the README waits to be committed");
    assert_eq!(harness.state().repos.len(), 2, "the new repository opens in a new tab");
    assert!(harness.state().notice.as_ref().is_some_and(|n| n.text == "Created repository notes."));
}

#[test]
fn create_and_remove_a_worktree_from_the_interface() {
    let repo = repository();
    let parent = temp_dir();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Create worktree").click();
    wait(&mut harness, "the worktree window", |h| h.state().tools.iter().any(|t| t.id() == "worktrees"));
    settle(&mut harness);
    // The parent folder is prefilled with a folder beside the repository, so replace it.
    replace_text(&mut harness, "Parent folder", &parent.path().display().to_string());
    harness.get_by_label_contains("Create worktree").scroll_to_me();
    harness.run_steps(3);
    let created = parent.path().join("feature");
    // On a slow runner a click can land before the button is ready, and `idle` then returns at
    // once because nothing started; it failed this way on Windows CI. Wait until the button is
    // enabled, click it, and wait for the folder itself.
    wait(&mut harness, "Create worktree to be enabled", |h| enabled(h, "Create worktree"));
    click_until(
        &mut harness,
        "the creation to start",
        |h| {
            if let Some(button) = h.query_by_label_contains("Create worktree").filter(|_| enabled(h, "Create worktree")) {
                button.click();
            }
        },
        |h| h.state().busy.is_some() || created.exists(),
    );
    wait(&mut harness, "the worktree folder to be created", |_| created.join("notes.txt").exists());
    idle(&mut harness);
    assert!(git(repo.path(), &["worktree", "list"]).contains("[feature]"));

    // Remove it again from its card, after confirming.
    settle(&mut harness);
    // The new worktree's card comes after the main worktree's, whose Remove is disabled.
    let remove = format!("{}  Remove", egui_phosphor::regular::TRASH);
    // The new worktree's card appears with the reread that follows the action; until then the
    // last Remove button is the main worktree's, which is disabled.
    wait(&mut harness, "the new worktree's card", |h| h.query_all_by_label(&remove).count() == 2);
    click_until(
        &mut harness,
        "the removal confirmation",
        |h| {
            if let Some(button) = h.query_all_by_label(&remove).last() {
                button.click();
            }
        },
        |h| h.query_by_label_contains("Remove worktree").is_some(),
    );
    // The confirmation waits until the worktree's status has been read.
    wait(&mut harness, "the worktree to be read", |h| enabled(h, "Remove worktree"));
    // The card can still be resizing as its status arrives, so a click can land on a stale frame;
    // click until the removal starts, then wait for the folder itself.
    click_until(
        &mut harness,
        "the removal to start",
        |h| {
            if let Some(button) = h.query_by_label_contains("Remove worktree") {
                button.scroll_to_me();
                button.click();
            }
        },
        |h| h.state().busy.is_some() || h.query_by_label_contains("Remove worktree").is_none() || !created.exists(),
    );
    wait(&mut harness, "the worktree folder to be removed", |_| !created.exists());
    idle(&mut harness);
    assert!(!git(repo.path(), &["worktree", "list"]).contains("[feature]"));
}

#[test]
fn track_and_untrack_an_lfs_pattern() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let lfs_installed = Command::new("git").args(["lfs", "version"]).output().is_ok_and(|o| o.status.success());

    repository_menu(&mut harness, &folder_name(repo.path()), "Git LFS");
    wait(&mut harness, "the LFS window", |h| h.query_by_role_and_label(egui::accesskit::Role::TextInput, "LFS pattern").is_some());
    settle(&mut harness);
    type_into(&mut harness, "LFS pattern", "*.psd");
    if !lfs_installed {
        // Without git-lfs, Git would commit matching files in full, so tracking is refused
        // and the window says why.
        assert!(format!("{:?}", harness.get_by_label("Track")).contains("disabled: true"));
        assert!(harness.query_all_by_label_contains("Git LFS is not installed").next().is_some());
        return;
    }
    harness.get_by_label("Track").click();
    idle(&mut harness);
    let attributes = std::fs::read_to_string(repo.path().join(".gitattributes")).unwrap_or_default();
    assert!(attributes.contains("*.psd filter=lfs"), "tracked: {attributes}");
    wait(&mut harness, "the tracked pattern", |h| h.query_by_label("Untrack").is_some());
    settle(&mut harness);
    harness.get_by_label("Untrack").click();
    idle(&mut harness);
    let attributes = std::fs::read_to_string(repo.path().join(".gitattributes")).unwrap_or_default();
    assert!(!attributes.contains("*.psd filter=lfs"), "untracked: {attributes}");
}

#[test]
fn lfs_locks_say_why_they_cannot_be_read_without_a_remote() {
    // The repository has no remote, so there is no LFS server to hold locks. Whether Git LFS is
    // installed decides which reason the section gives first.
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let lfs_installed = Command::new("git").args(["lfs", "version"]).output().is_ok_and(|o| o.status.success());

    repository_menu(&mut harness, &folder_name(repo.path()), "Git LFS");
    wait(&mut harness, "the LFS window", |h| h.query_by_label("LFS pattern").is_some());
    let reason = if lfs_installed { "This repository has no remote" } else { "Git LFS is missing" };
    wait(&mut harness, "the locks message", |h| h.query_all_by_label_contains("file locks cannot be read").next().is_some());
    assert!(harness.query_all_by_label_contains(reason).next().is_some(), "the locks section says why: {reason}");
    assert!(harness.query_all_by_label_contains("Refresh").next().is_some(), "the locks section has a Refresh button");
}

#[test]
fn lfs_files_offer_lock_items_in_the_changes_menu_only_when_tracked() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join(".gitattributes"), "*.psd filter=lfs diff=lfs merge=lfs -text\n").unwrap();
    std::fs::write(path.join("art.psd"), "pretend image\n").unwrap();
    std::fs::write(path.join("extra.txt"), "plain\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("art.psd").click_secondary();
    wait(&mut harness, "the Lock item for a tracked file", |h| h.query_by_label_contains("Lock file (LFS)").is_some());
    assert!(harness.query_by_label_contains("Unlock file (LFS)").is_some());
    settle(&mut harness);
    // Close the menu, then check a file that no pattern tracks.
    harness.key_press(Key::Escape);
    settle(&mut harness);
    harness.get_by_label("extra.txt").click_secondary();
    settle(&mut harness);
    assert!(harness.query_by_label_contains("Lock file (LFS)").is_none(), "an untracked file has no lock item");
}

#[test]
fn recent_repositories_reopen_after_their_tab_closes() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    harness.state_mut().open(second.path().to_path_buf());
    loaded(&mut harness);
    assert_eq!(harness.state().repos.len(), 2);

    let first_name = folder_name(first.path());
    harness.get_by_label(&format!("Close {first_name}")).click();
    settle(&mut harness);
    assert_eq!(harness.state().repos.len(), 1);

    harness.get_by_label(&format!("Recent repository {first_name}")).click();
    loaded(&mut harness);
    assert_eq!(harness.state().repos.len(), 2, "reopened from Recent");
    assert_eq!(harness.state().snapshot().map(|s| s.name.clone()), Some(first_name));
}

/// Closes the tab of `first`, so only `second` stays open, and returns the folder name of `first`.
fn close_first_of_two(harness: &mut Harness<'static, NiceGitApp>, first: &Path, second: &Path) -> String {
    harness.state_mut().open(second.to_path_buf());
    loaded(harness);
    let first_name = folder_name(first);
    harness.get_by_label(&format!("Close {first_name}")).click();
    settle(harness);
    assert_eq!(harness.state().repos.len(), 1);
    first_name
}

/// Whether the settings still list a repository whose folder is named `name`.
fn recent_has_folder(harness: &Harness<'static, NiceGitApp>, name: &str) -> bool {
    harness.state().settings.recent.iter().any(|path| path.file_name().is_some_and(|folder| folder == name))
}

#[test]
fn removing_a_recent_repository_forgets_it_and_keeps_the_folder() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_name = close_first_of_two(&mut harness, first.path(), second.path());

    // The × appears while the pointer is over the row.
    harness.get_by_label(&format!("Recent repository {first_name}")).hover();
    settle(&mut harness);
    harness.get_by_label(&format!("Remove {first_name} from recent repositories")).click();
    settle(&mut harness);

    assert!(harness.query_by_label(&format!("Recent repository {first_name}")).is_none(), "the row is gone");
    assert!(!recent_has_folder(&harness, &first_name), "settings forget the repository");
    assert!(first.path().is_dir(), "the folder is not deleted");
}

#[test]
fn collapsing_recent_repositories_hides_its_rows_and_remembers_the_choice() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_name = close_first_of_two(&mut harness, first.path(), second.path());
    assert!(harness.query_by_label(&format!("Recent repository {first_name}")).is_some());

    harness.get_by_label_contains("RECENT REPOSITORIES").click();
    settle(&mut harness);
    assert!(harness.query_by_label(&format!("Recent repository {first_name}")).is_none(), "collapsed rows are hidden");
    assert!(!harness.state().settings.recent_repositories_open, "the choice is in settings");

    harness.get_by_label_contains("RECENT REPOSITORIES").click();
    settle(&mut harness);
    assert!(harness.query_by_label(&format!("Recent repository {first_name}")).is_some(), "expanded again");
    assert!(harness.state().settings.recent_repositories_open);
}

#[test]
fn a_missing_recent_folder_is_greyed_and_remove_missing_forgets_it() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    // A folder that was never there, as one moved or deleted since it was opened.
    let gone = repo.path().join("deleted-repository");
    harness.state_mut().settings.remember(gone.clone());
    settle(&mut harness);

    assert!(has_label(&harness, "Folder not found"));
    // A missing folder cannot be opened, so a click leaves the tab list alone.
    harness.get_by_label("Recent repository deleted-repository, folder not found").click();
    settle(&mut harness);
    assert_eq!(harness.state().repos.len(), 1);

    harness.get_by_label("Remove missing").click();
    settle(&mut harness);
    assert!(!recent_has_folder(&harness, "deleted-repository"), "the missing folder is forgotten");
    assert!(!has_label(&harness, "Folder not found"));
    assert!(repo.path().is_dir());
}

#[test]
fn clear_all_recent_repositories_asks_first_and_keeps_the_folders() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_name = close_first_of_two(&mut harness, first.path(), second.path());

    harness.get_by_label("Clear all…").click();
    settle(&mut harness);
    assert!(recent_has_folder(&harness, &first_name), "nothing is cleared before confirming");
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Clear").click();
    settle(&mut harness);

    assert!(!recent_has_folder(&harness, &first_name));
    assert!(!has_label(&harness, "RECENT REPOSITORIES"), "an empty list has no section");
    assert!(first.path().is_dir() && second.path().is_dir());
}

#[test]
fn save_an_identity_profile_and_apply_it_from_the_palette() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(repo.path()), "Repository settings");
    wait(&mut harness, "the identity form", |h| h.query_by_role_and_label(egui::accesskit::Role::TextInput, "Name").is_some());
    settle(&mut harness);
    harness.get_by_label_contains("Profiles").click();
    settle(&mut harness);
    // The form reads the identity in the background; saving is enabled once it has.
    wait(&mut harness, "the identity to load", |h| {
        h.query_by_label_contains("Save as profile").is_some_and(|node| !format!("{node:?}").contains("disabled: true"))
    });
    harness.get_by_label_contains("Save as profile").click();
    settle(&mut harness);
    harness.state_mut().tools.clear();

    // Change the identity outside NiceGit, then put the saved profile back.
    git(repo.path(), &["config", "user.name", "Someone Else"]);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("use identity test".into()));
    wait(&mut harness, "the profile command", |h| h.query_by_label("Use identity Test").is_some());
    harness.key_press(Key::Enter);
    idle(&mut harness);
    assert_eq!(git(repo.path(), &["config", "user.name"]), "Test");
    assert_eq!(git(repo.path(), &["config", "user.email"]), "test@example.invalid");
}

/// Loads this project's own pull requests and issues from github.com with the signed-in
/// GitHub CLI. Needs network access and `gh auth login`, so it runs only on request:
/// `cargo test -p nicegit -- --ignored github`.
#[test]
#[ignore]
fn github_pull_requests_and_issues_load_from_github() {
    let repo = repository();
    git(repo.path(), &["remote", "add", "origin", "https://github.com/daniaalnadir/NiceGit.git"]);
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label_contains("PULL REQUESTS").click();
    settle(&mut harness);
    harness.get_all_by_label_contains("Load from GitHub").next().expect("load button").click();
    settle(&mut harness);
    harness.get_by_label("origin").click();
    // The open pull requests list in the sidebar, read live from github.com, with their count.
    wait(&mut harness, "pull requests in the sidebar", |h| h.query_all_by_label_contains("Port NiceGit to Rust").next().is_some());
    let loaded = harness.state().repo().and_then(|r| r.github[0].as_ref()).map(|l| l.items.len()).unwrap_or(0);
    assert!(loaded >= 1, "the sidebar counts loaded pull requests");
    // The window offers closed and merged pull requests and the Issues tab.
    harness.get_by_label("Open GitHub window").click();
    wait(&mut harness, "pull requests from GitHub", |h| h.query_all_by_label_contains("Open in browser").next().is_some());
    assert!(harness.query_all_by_label_contains("Port NiceGit to Rust").next().is_some(), "lists the open pull request");
    // Closed and merged pull requests load when chosen, such as #33.
    settle(&mut harness);
    harness.get_by_label("Merged").click();
    wait(&mut harness, "merged pull requests", |h| h.query_all_by_label_contains("Rewrite the README").next().is_some());
    // The Issues tab loads too; this project may have none, which shows an empty state.
    settle(&mut harness);
    harness.get_by_label_contains("Issues").click();
    wait(&mut harness, "issues from GitHub", |h| {
        h.query_all_by_label_contains("Open in browser").next().is_some()
            || h.query_all_by_label_contains("No open issues").next().is_some()
            || h.query_all_by_label_contains("No issues").next().is_some()
    });
}

/// A pull request row's menu opens Check out locally with the default branch name, and the
/// dialog's button fetches the pull request into that branch and switches to it.
#[test]
fn check_out_a_pull_request_from_its_row() {
    let repo = repository();
    // origin keeps the pull request's head under refs/pull/7/head, as GitHub does.
    let origin = temp_dir();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let origin_path = origin.path().to_str().expect("UTF-8 temp path").to_string();
    git(repo.path(), &["remote", "add", "origin", &origin_path]);
    git(repo.path(), &["push", "-q", "origin", "main"]);
    git(repo.path(), &["switch", "-q", "-c", "pull-request-work"]);
    std::fs::write(repo.path().join("review.txt"), "reviewed\n").unwrap();
    git(repo.path(), &["add", "review.txt"]);
    git(repo.path(), &["commit", "-q", "-m", "Add the review file"]);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    git(repo.path(), &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    git(repo.path(), &["switch", "-q", "main"]);
    git(repo.path(), &["branch", "-q", "-D", "pull-request-work"]);

    let mut harness = open(repo.path());
    loaded(&mut harness);
    let item = nicegit_core::github::GitHubItem {
        number: 7,
        title: "Add the review file".into(),
        url: "https://github.com/acme/app/pull/7".into(),
        author: Some("octocat".into()),
        state: Some("OPEN".into()),
        is_draft: false,
        labels: Vec::new(),
    };
    harness.state_mut().repos[0].github[0] = Some(crate::ui::github_section::GitHubList::loaded("origin", vec![item]));
    harness.get_by_label_contains("PULL REQUESTS").click();
    settle(&mut harness);

    harness.get_by_label_contains("#7  Add the review file").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Check out locally").click();
    wait(
        &mut harness,
        "the check out dialog",
        |h| matches!(&h.state().dialog, Some(crate::ui::dialogs::Dialog::CheckOutPullRequest { local, .. }) if local == "pr/7-add-the-review-file"),
    );
    settle(&mut harness);
    harness.get_by_label("Check out").click();
    idle(&mut harness);

    assert_eq!(git(repo.path(), &["symbolic-ref", "--short", "HEAD"]), "pr/7-add-the-review-file");
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]), head, "the branch is at the pull request's head");
    assert!(repo.path().join("review.txt").exists());
}

/// An issue's Start work dialog opens from the row's menu with the branch named from the title,
/// and its button creates and checks out that branch at HEAD. Nothing reaches GitHub: the issue
/// list is stubbed.
#[test]
fn start_work_on_an_issue_creates_its_branch_at_head() {
    let repo = repository();
    let origin = temp_dir();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let origin_path = origin.path().to_str().expect("UTF-8 temp path").to_string();
    git(repo.path(), &["remote", "add", "origin", &origin_path]);
    git(repo.path(), &["push", "-q", "origin", "main"]);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);

    let mut harness = open(repo.path());
    loaded(&mut harness);
    let item = nicegit_core::github::GitHubItem {
        number: 12,
        title: "Login fails on Safari!".into(),
        url: "https://github.com/acme/app/issues/12".into(),
        author: Some("octocat".into()),
        state: Some("OPEN".into()),
        is_draft: false,
        labels: Vec::new(),
    };
    harness.state_mut().repos[0].github[1] = Some(crate::ui::github_section::GitHubList::loaded("origin", vec![item]));
    harness.get_by_label_contains("ISSUES").click();
    settle(&mut harness);

    harness.get_by_label_contains("#12  Login fails on Safari!").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Start work").click();
    wait(
        &mut harness,
        "the start work dialog",
        |h| matches!(&h.state().dialog, Some(crate::ui::dialogs::Dialog::StartIssueWork { local, .. }) if local == "12-login-fails-on-safari"),
    );
    settle(&mut harness);
    // The button can still be waiting for the dialog's background read on a slow runner, so the
    // click is repeated until the dialog closes.
    click_until(
        &mut harness,
        "the Start work button to run",
        |h| {
            if let Some(button) = h.query_by_label("Start work") {
                button.click();
            }
        },
        |h| !matches!(h.state().dialog, Some(crate::ui::dialogs::Dialog::StartIssueWork { .. })),
    );
    idle(&mut harness);
    wait(&mut harness, "the new branch to be checked out", |_| {
        git(repo.path(), &["symbolic-ref", "--short", "HEAD"]) == "12-login-fails-on-safari"
    });

    assert_eq!(git(repo.path(), &["symbolic-ref", "--short", "HEAD"]), "12-login-fails-on-safari");
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]), head);
    let notice = harness.state().notice.as_ref().map(|notice| notice.text.clone()).unwrap_or_default();
    assert!(notice.contains("issue #12"), "the notice names the issue: {notice}");
}

/// The remote's default branch is chosen from the dialog. Its tip is checked again when the button
/// is pressed, so a default branch that moved after it was shown creates nothing.
#[test]
fn start_work_refuses_a_default_branch_that_moved_after_it_was_shown() {
    let repo = repository();
    let origin = temp_dir();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let origin_path = origin.path().to_str().expect("UTF-8 temp path").to_string();
    git(repo.path(), &["remote", "add", "origin", &origin_path]);
    git(repo.path(), &["push", "-q", "origin", "main"]);
    let shown = git(repo.path(), &["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("notes.txt"), "moved\n").unwrap();
    git(repo.path(), &["commit", "-qam", "Move the default branch"]);
    git(repo.path(), &["push", "-q", "origin", "main"]);

    let mut harness = open(repo.path());
    loaded(&mut harness);
    let item = nicegit_core::github::GitHubItem {
        number: 12,
        title: "Login fails".into(),
        url: "https://github.com/acme/app/issues/12".into(),
        author: None,
        state: Some("OPEN".into()),
        is_draft: false,
        labels: Vec::new(),
    };
    harness.state_mut().repos[0].github[1] = Some(crate::ui::github_section::GitHubList::loaded("origin", vec![item]));
    harness.get_by_label_contains("ISSUES").click();
    settle(&mut harness);
    harness.get_by_label_contains("#12  Login fails").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Start work").click();
    wait(&mut harness, "the start work dialog", |h| matches!(&h.state().dialog, Some(crate::ui::dialogs::Dialog::StartIssueWork { .. })));
    // The default branch was read as the earlier tip, as a stubbed background read would give.
    let stub = nicegit_core::github::DefaultBranchStart { remote: "origin".into(), branch: "main".into(), tip: shown.clone() };
    if let Some(crate::ui::dialogs::Dialog::StartIssueWork { default, .. }) = &mut harness.state_mut().dialog {
        *default = crate::tools::Task::ready(Ok(stub));
    }
    settle(&mut harness);
    harness.get_by_label_contains("(the default branch)").click();
    settle(&mut harness);
    // Choosing the default branch starts a background read, so the button is clicked once idle.
    idle(&mut harness);
    harness.get_by_label("Start work").click();
    idle(&mut harness);

    let notice = harness.state().notice.as_ref().map(|notice| notice.text.clone()).unwrap_or_default();
    assert!(notice.contains("changed since it was shown"), "{notice}");
    assert_eq!(git(repo.path(), &["symbolic-ref", "--short", "HEAD"]), "main");
    assert!(git(repo.path(), &["branch", "--list", "12-login-fails"]).is_empty(), "no branch was created");
}

#[test]
fn double_clicking_a_panel_edge_restores_its_width() {
    use egui::containers::panel::PanelState;
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    settle(&mut harness);
    let id = crate::app::panel_id(&harness.ctx, "sidebar");
    let width = |h: &Harness<'static, NiceGitApp>| PanelState::load(&h.ctx, id).map(|s| s.size().x).unwrap_or_default();
    let default = width(&harness);

    // Drag the sidebar's edge wider.
    let edge = PanelState::load(&harness.ctx, id).expect("sidebar shown").outer_rect.right_center();
    harness.hover_at(edge);
    harness.step();
    let pressed = |down: bool, pos: egui::Pos2| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    };
    harness.event(pressed(true, edge));
    harness.step();
    for step in 1..=10 {
        harness.event(egui::Event::PointerMoved(edge + egui::vec2(8.0 * step as f32, 0.0)));
        harness.step();
    }
    harness.event(pressed(false, edge + egui::vec2(80.0, 0.0)));
    settle(&mut harness);
    let dragged = width(&harness);
    assert!(dragged > default + 40.0, "the drag widened the sidebar: {default} -> {dragged}");

    // Double-click the edge: the default width comes back.
    let edge = PanelState::load(&harness.ctx, id).unwrap().outer_rect.right_center();
    harness.hover_at(edge);
    harness.step();
    for _ in 0..2 {
        harness.event(pressed(true, edge));
        harness.event(pressed(false, edge));
        harness.step();
    }
    settle(&mut harness);
    let restored = width(&harness);
    assert!((restored - default).abs() < 2.0, "restored {restored} to the default {default}");
}

/// With the repositories column hidden, its Show button sits at the top left of the sidebar, under
/// the toolbar, and
/// showing the column forgets recent repositories whose folders are gone.
#[test]
fn showing_the_hidden_repositories_column_from_the_top_left_forgets_missing_folders() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_name = close_first_of_two(&mut harness, first.path(), second.path());
    let gone = second.path().join("deleted-repository");
    harness.state_mut().settings.remember(gone);
    harness.state_mut().settings.show_repositories = false;
    settle(&mut harness);
    assert!(harness.query_by_label("Hide repositories").is_none(), "the column is hidden");

    let show = harness.get_by_label("Show repositories");
    assert!(show.rect().left() < 60.0, "the toggle is at the left edge of the window: {:?}", show.rect());
    // The toolbar spans the top of the window; the toggle is just under it, not in the status bar.
    assert!(show.rect().top() < 120.0, "the toggle is at the top of the window, not in the status bar: {:?}", show.rect());
    show.click();
    settle(&mut harness);

    assert!(harness.state().settings.show_repositories);
    assert!(!recent_has_folder(&harness, "deleted-repository"), "the missing folder is forgotten on showing the list");
    assert!(harness.query_by_label(&format!("Recent repository {first_name}")).is_some(), "an existing one stays");
}

/// The repository menu lists recent repositories, so they open even with the column hidden.
#[test]
fn the_repository_menu_reopens_a_recent_repository() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_name = close_first_of_two(&mut harness, first.path(), second.path());
    harness.state_mut().settings.show_repositories = false;
    settle(&mut harness);

    repository_menu(&mut harness, &folder_name(second.path()), "Recent repositories");
    harness.get_by_label_contains(&format!("  {first_name}")).click();
    loaded(&mut harness);
    assert_eq!(harness.state().repos.len(), 2, "reopened from the repository menu");
    assert_eq!(harness.state().snapshot().map(|s| s.name.clone()), Some(first_name));
}

/// Settings fits a short window: its close button stays on screen and the settings scroll, and
/// Escape or Command-W closes it.
#[test]
fn settings_fits_a_short_window_and_closes_from_the_keyboard() {
    let repo = repository();
    let path = repo.path().to_path_buf();
    let mut harness = Harness::builder().with_size(egui::vec2(1100.0, 640.0)).build_eframe(move |cc| NiceGitApp::new(cc, Some(path)));
    loaded(&mut harness);

    harness.state_mut().show_settings = true;
    settle(&mut harness);
    let close = harness.get_by_label("Close window").rect();
    assert!(close.top() >= 0.0 && close.bottom() <= 640.0, "the close button is on screen: {close:?}");
    // The window settles into place over its first frames, as its contents are measured.
    harness.run_steps(4);
    harness.get_by_label("Close window").click();
    settle(&mut harness);
    assert!(!harness.state().show_settings, "the close button closes Settings");

    harness.state_mut().show_settings = true;
    settle(&mut harness);
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(!harness.state().show_settings, "Escape closes Settings");

    harness.state_mut().show_settings = true;
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    settle(&mut harness);
    assert!(!harness.state().show_settings, "Command-W closes Settings");
    assert_eq!(harness.state().repos.len(), 1, "Command-W closed Settings, not the repository tab");
}

/// A long commit description is held to about eight lines that scroll, so the commit's details
/// below it stay in view; a short one is shown whole.
#[test]
fn a_long_commit_description_scrolls_in_a_box_of_about_eight_lines() {
    let repo = repository();
    let path = repo.path();
    let body: String = (1..=40).map(|n| format!("Description line {n}\n")).collect();
    std::fs::write(path.join("long.txt"), "long\n").unwrap();
    git(path, &["add", "long.txt"]);
    git(path, &["commit", "-q", "-m", &format!("A long description\n\n{body}")]);
    let long = git(path, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("short.txt"), "short\n").unwrap();
    git(path, &["add", "short.txt"]);
    git(path, &["commit", "-q", "-m", "A short description\n\nOne line of detail."]);
    let short = git(path, &["rev-parse", "HEAD"]);

    // The inspector is on the right, so of the labels the graph and the inspector share, its own
    // is the right-most.
    let rightmost = |h: &Harness<'static, NiceGitApp>, label: &str| {
        h.get_all_by_label(label).map(|node| node.rect()).max_by(|a, b| a.left().total_cmp(&b.left()))
    };
    let gap = |h: &Harness<'static, NiceGitApp>, subject: &str| {
        let subject = rightmost(h, subject).expect("the subject in the inspector");
        let author = rightmost(h, "Test").expect("the author in the inspector");
        author.top() - subject.bottom()
    };
    let mut harness = open(path);
    loaded(&mut harness);
    harness.state_mut().select_commit(long);
    wait(&mut harness, "the long commit's details", |h| {
        h.query_all_by_label("A long description").count() >= 2 && h.query_all_by_label("Test").count() >= 1
    });
    settle(&mut harness);
    let long_gap = gap(&harness, "A long description");
    assert!(long_gap < 260.0, "the author sits below about eight lines of description, not forty: {long_gap}");
    assert!(long_gap > 120.0, "the description shows several lines: {long_gap}");

    harness.state_mut().select_commit(short);
    wait(&mut harness, "the short commit's details", |h| h.query_all_by_label("One line of detail.").count() >= 1);
    settle(&mut harness);
    let short_gap = gap(&harness, "A short description");
    assert!(short_gap < 100.0, "a short description is shown whole, with no box: {short_gap}");
}

#[test]
fn staged_files_keep_half_the_room_below_a_long_unstaged_list() {
    let repo = repository();
    let path = repo.path();
    for n in 0..200 {
        std::fs::write(path.join(format!("untracked-{n:03}.txt")), "new\n").unwrap();
    }
    std::fs::write(path.join("zz-staged.txt"), "staged\n").unwrap();
    git(path, &["add", "zz-staged.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "both sections", |h| has_label(h, "Staged files (1)") && has_label(h, "Unstaged files (200)"));
    settle(&mut harness);
    let screen = harness.ctx.content_rect();
    let header = harness.get_by_label("Staged files (1)").rect();
    let row = harness.get_by_label("zz-staged.txt").rect();
    assert!(row.bottom() <= screen.bottom(), "the staged file is on screen: {row:?} in {screen:?}");
    assert!(row.top() >= header.bottom() - 1.0, "the staged file sits under its own header");
    // The unstaged list scrolls in its own area: its last file is out of sight, above the staged header.
    let last = harness.get_by_label("untracked-199.txt").rect();
    assert!(last.top() > header.top(), "the unstaged list runs on past its area, which scrolls");
    // The two lists share the room equally, though only one file is staged: the unstaged list runs
    // from its header to the separator above the staged header, and the staged list from its header
    // to the commit box.
    let unstaged_top = harness.get_by_label("Unstaged files (200)").rect().bottom();
    let commit_top = harness.get_by_label("Commit summary").rect().top();
    let unstaged_room = header.top() - unstaged_top;
    let staged_room = commit_top - header.bottom();
    assert!(
        (unstaged_room - staged_room).abs() < 60.0,
        "the lists get about the same room: unstaged {unstaged_room}, staged {staged_room}"
    );
}
