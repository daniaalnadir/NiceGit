//! Interface tests for automatic refresh, drag-to-merge, diff options, image comparison, the
//! file editor, paging through history, GitHub links, and patches.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::Harness;
use egui_phosphor::regular as icon;
use nicegit_core::diff::DiffLineKind;

use crate::app::NiceGitApp;
use crate::settings::Workspace;
use crate::ui_tests::*;

type App = Harness<'static, NiceGitApp>;

/// Whether any widget's label contains `text`.
fn shows(harness: &App, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

fn commit_file(dir: &Path, file: &str, contents: &[u8], message: &str) {
    std::fs::write(dir.join(file), contents).unwrap();
    git(dir, &["add", "--", file]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// Whether the diff shown for the selected change has added or removed lines.
fn diff_has_changes(harness: &App) -> Option<bool> {
    let repo = harness.state().repo()?;
    if repo.diff_loading {
        return None;
    }
    let diff = repo.diff.as_ref()?;
    Some(diff.lines.iter().any(|line| matches!(line.kind, DiffLineKind::Addition | DiffLineKind::Deletion)))
}

#[test]
fn changes_made_in_another_app_appear_without_refreshing() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    // Changes within moments of a load are taken to be NiceGit's own, so wait past that first.
    std::thread::sleep(Duration::from_millis(600));
    let start = Instant::now();
    std::fs::write(path.join("outside.txt"), "made in another app\n").unwrap();
    wait(&mut harness, "the outside change", |h| {
        h.state().snapshot().is_some_and(|s| s.status.iter().any(|entry| entry.path == "outside.txt"))
    });
    // The periodic refresh is every 30 seconds; this one came from the file watcher.
    assert!(start.elapsed() < Duration::from_secs(10), "refreshed after {:?}", start.elapsed());
    assert!(shows(&harness, "outside.txt"), "the Changes panel lists the new file");
}

#[test]
fn commits_made_in_another_app_in_a_linked_worktree_appear_without_refreshing() {
    let repo = repository();
    let folder = temp_dir();
    let path = folder.path().join("linked");
    git(repo.path(), &["worktree", "add", "-q", path.to_str().unwrap(), "-b", "linked"]);
    let mut harness = open(&path);
    loaded(&mut harness);

    // Its Git directory is outside the folder, so the watcher must follow it to see the commit.
    std::thread::sleep(Duration::from_millis(600));
    let start = Instant::now();
    git(&path, &["commit", "-q", "--allow-empty", "-m", "Made outside"]);
    wait(&mut harness, "the commit made outside", |h| {
        h.state().snapshot().is_some_and(|s| s.commits.iter().any(|commit| commit.subject == "Made outside"))
    });
    // The periodic refresh is every 30 seconds; this one came from the file watcher.
    assert!(start.elapsed() < Duration::from_secs(10), "refreshed after {:?}", start.elapsed());

    // A second commit, after the first refresh, must come from the watcher too. As above, it
    // waits past the moments after a load, which are taken to be NiceGit's own changes.
    std::thread::sleep(Duration::from_millis(600));
    let head = harness.state().snapshot().and_then(|s| s.head_hash.clone());
    let start = Instant::now();
    git(&path, &["commit", "-q", "--allow-empty", "-m", "Made outside again"]);
    wait(&mut harness, "the head to move", |h| h.state().snapshot().is_some_and(|s| s.head_hash != head));
    assert!(start.elapsed() < Duration::from_secs(10), "refreshed after {:?}", start.elapsed());
}

#[test]
fn drag_a_branch_onto_the_current_branch_to_merge_it() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"from feature\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);

    let from = harness.get_all_by_label("feature").next().expect("feature row").rect().center();
    let to = harness.get_all_by_label("main").next().expect("main row").rect().center();
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    for step in 1..=6 {
        harness.hover_at(from + (to - from) * (step as f32 / 6.0));
        harness.step();
    }
    harness.drop_at(to);
    harness.step();
    wait(&mut harness, "the merge or rebase choice", |h| shows(h, "Integrate feature"));
    settle(&mut harness);

    harness.get_by_label(&format!("{}  Merge…", icon::GIT_MERGE)).click();
    wait(&mut harness, "the merge confirmation", |h| shows(h, "Merge feature into main?"));
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Merge").click();
    idle(&mut harness);
    wait(&mut harness, "the merge", |_| git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count() == 3);
    assert_eq!(std::fs::read_to_string(path.join("side.txt")).unwrap(), "from feature\n");
}

/// Whether the loaded history has a commit with this subject.
fn history_has_subject(harness: &App, subject: &str) -> bool {
    harness.state().snapshot().is_some_and(|snapshot| snapshot.commits.iter().any(|commit| commit.subject == subject))
}

/// A repository whose `feature` branch has a commit of its own, with the checkout back on `main`.
fn repository_with_feature_commit() -> tempfile::TempDir {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"from feature\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    repo
}

#[test]
fn hide_a_branch_in_the_graph_from_the_sidebar_and_show_it_again() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    assert!(history_has_subject(&harness, "Work on the feature"), "the feature's commit is in the graph");

    harness.get_all_by_label("feature").next().expect("feature row").hover();
    harness.step();
    harness.get_all_by_label("feature").next().expect("feature row").click_secondary();
    wait(&mut harness, "the sidebar menu", |h| shows(h, "Hide in graph"));
    harness.get_by_label_contains("Hide in graph").hover();
    harness.step();
    harness.get_by_label_contains("Hide in graph").click();
    wait(&mut harness, "the reload without the feature's commit", |h| !history_has_subject(h, "Work on the feature"));
    settle(&mut harness);
    assert!(shows(&harness, "1 branch hidden."), "the hidden note shows");

    harness.get_by_label("Show all").hover();
    harness.step();
    harness.get_by_label("Show all").click();
    wait(&mut harness, "the feature's commit to come back", |h| history_has_subject(h, "Work on the feature"));
    settle(&mut harness);
    assert!(!shows(&harness, "branch hidden."), "the note goes once every branch is shown");
}

#[test]
fn show_only_a_branch_from_the_sidebar_and_show_all_again() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    // A third branch with a commit of its own, which the solo walk must leave out.
    git(path, &["switch", "-q", "-c", "other"]);
    commit_file(path, "other.txt", b"from other\n", "Work on the other branch");
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    assert!(history_has_subject(&harness, "Work on the other branch"), "the other branch's commit is in the graph");

    harness.get_all_by_label("feature").next().expect("feature row").hover();
    harness.step();
    harness.get_all_by_label("feature").next().expect("feature row").click_secondary();
    wait(&mut harness, "the sidebar menu", |h| shows(h, "Show only this branch"));
    harness.get_by_label_contains("Show only this branch").hover();
    harness.step();
    harness.get_by_label_contains("Show only this branch").click();
    wait(&mut harness, "the reload with only the feature's commits", |h| !history_has_subject(h, "Work on the other branch"));
    settle(&mut harness);
    assert!(history_has_subject(&harness, "Work on the feature"), "the solo branch's commit stays");
    assert!(shows(&harness, "Showing only feature."), "the note shows");

    harness.get_by_label("Show all").hover();
    harness.step();
    harness.get_by_label("Show all").click();
    wait(&mut harness, "the other branch's commit to come back", |h| history_has_subject(h, "Work on the other branch"));
    settle(&mut harness);
    assert!(!shows(&harness, "Showing only"), "the note goes once the graph shows every branch");
}

#[test]
fn a_click_on_a_branch_label_selects_its_commit() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    let feature_tip = git(path, &["rev-parse", "feature"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Branch label feature").click();
    settle(&mut harness);
    assert!(
        matches!(&harness.state().repo().expect("repository").selection, crate::app::Selection::Commit { hash, .. } if *hash == feature_tip),
        "the label's commit is selected"
    );
}

#[test]
fn a_right_click_on_a_label_right_after_selecting_it_keeps_the_menu_open() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    // The right click lands before the commit's details arrive. Their arrival shows the inspector
    // for the first time, which makes egui discard a frame, and the menu must survive that frame.
    harness.get_by_label("Branch label feature").hover();
    harness.step();
    harness.get_by_label("Branch label feature").click();
    harness.get_by_label("Branch label feature").click_secondary();
    harness.run_steps(20);
    assert!(shows(&harness, "Hide in graph"), "the label's menu stays open after the right click");
}

#[test]
fn hide_a_branch_from_its_graph_label_and_the_current_branch_cannot_be_hidden() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Branch label feature").click_secondary();
    wait(&mut harness, "the label's menu", |h| shows(h, "Hide in graph"));
    harness.get_by_label_contains("Hide in graph").hover();
    harness.step();
    harness.get_by_label_contains("Hide in graph").click();
    wait(&mut harness, "the reload without the feature's commit", |h| !history_has_subject(h, "Work on the feature"));
    settle(&mut harness);
    assert!(shows(&harness, "1 branch hidden."));

    harness.get_all_by_label("main").next().expect("main row").hover();
    harness.step();
    harness.get_all_by_label("main").next().expect("main row").click_secondary();
    wait(&mut harness, "the main menu", |h| shows(h, "Hide in graph"));
    assert!(harness.get_by_label_contains("Hide in graph").accesskit_node().is_disabled(), "the current branch's item is disabled");
}

#[test]
fn squash_a_diverged_branch_into_staged_changes_from_the_merge_confirmation() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"from feature\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(&mut harness, "the merge confirmation", |h| shows(h, "Merge feature into main?"));
    settle(&mut harness);
    harness.get_by_label("Squash into staged changes").click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Squash").click();
    idle(&mut harness);
    wait(&mut harness, "the squash notice", |h| {
        h.state().notice.as_ref().is_some_and(|n| n.text == "Staged feature's changes as a squash. Review and commit them.")
    });

    assert_eq!(git(path, &["rev-parse", "HEAD"]), before, "HEAD does not move");
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "side.txt", "the feature's file is staged");
    assert!(!path.join(".git/MERGE_HEAD").exists(), "no merge is in progress");
    wait(&mut harness, "the commit summary", |h| h.state().repo().is_some_and(|r| r.draft.summary == "Squash merge of feature"));
}

#[test]
fn always_create_a_merge_commit_for_a_branch_that_could_fast_forward() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "-c", "ahead"]);
    commit_file(path, "side.txt", b"from ahead\n", "Work ahead of main");
    let ahead_tip = git(path, &["rev-parse", "ahead"]);
    git(path, &["switch", "-q", "main"]);
    let main_tip = git(path, &["rev-parse", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("ahead").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(&mut harness, "the merge confirmation", |h| shows(h, "Merge ahead into main?"));
    settle(&mut harness);
    harness.get_by_label("Always create a merge commit").click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Merge").click();
    idle(&mut harness);
    wait(&mut harness, "the merge commit", |_| git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count() == 3);

    assert_eq!(git(path, &["rev-parse", "HEAD^1"]), main_tip, "the first parent is the old main");
    assert_eq!(git(path, &["rev-parse", "HEAD^2"]), ahead_tip, "the second parent is the merged branch");
}

#[test]
fn hide_whitespace_leaves_out_whitespace_only_changes() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\n  second  \n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));
    settle(&mut harness);

    harness.get_by_role_and_label(Role::CheckBox, "Hide whitespace").click();
    wait(&mut harness, "the diff without whitespace", |h| h.state().settings.ignore_whitespace && diff_has_changes(h) == Some(false));
    // The reloaded diff lays the panel out again; click once it has settled.
    settle(&mut harness);

    harness.get_by_role_and_label(Role::CheckBox, "Hide whitespace").click();
    let start = Instant::now();
    while !(!harness.state().settings.ignore_whitespace && diff_has_changes(&harness) == Some(true)) {
        harness.step();
        std::thread::sleep(Duration::from_millis(15));
        let repo = harness.state().repo().unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the full diff did not return: ignore_whitespace {}, diff loading {}, diff lines {:?}, selection {:?}",
            harness.state().settings.ignore_whitespace,
            repo.diff_loading,
            repo.diff.as_ref().map(|d| d.lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>()),
            repo.selection,
        );
    }
}

#[test]
fn compare_shows_both_versions_of_a_changed_image() {
    let repo = repository();
    let path = repo.path();
    let image = |width, height| {
        let file = path.join("icon.png");
        image::RgbaImage::from_pixel(width, height, image::Rgba([40, 120, 200, 255])).save(&file).unwrap();
    };
    image(4, 3);
    git(path, &["add", "icon.png"]);
    git(path, &["commit", "-q", "-m", "Add the icon"]);
    image(8, 6);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add the icon").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Compare with working files").click();
    wait(&mut harness, "the changed image", |h| h.query_by_role_and_label(Role::Button, "icon.png").is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "icon.png").click();
    wait(&mut harness, "both images", |h| shows(h, "4 × 3") && shows(h, "8 × 6"));
}

#[test]
fn compare_a_branch_with_the_current_branch_from_its_menu() {
    let repo = repository_with_feature_commit();
    let path = repo.path();
    commit_file(path, "main.txt", b"on main\n", "Work on main");
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_all_by_label("feature").next().expect("feature row").hover();
    harness.step();
    harness.get_all_by_label("feature").next().expect("feature row").click_secondary();
    wait(&mut harness, "the sidebar menu", |h| shows(h, "Compare with main"));
    harness.get_by_label_contains("Compare with main").hover();
    harness.step();
    harness.get_by_label_contains("Compare with main").click();
    wait(&mut harness, "the comparison", |h| shows(h, "1 commit on feature that main does not have"));
    // The fixture's own "Add a second line" is on main too, so main has two commits of its own.
    assert!(shows(&harness, "2 commits on main that feature does not have"), "main's commits are counted on their side");

    harness.get_by_label_contains("Changed files").hover();
    harness.step();
    harness.get_by_label_contains("Changed files").click();
    wait(&mut harness, "the files merging feature would change", |h| h.query_by_role_and_label(Role::Button, "side.txt").is_some());
}

#[test]
fn edit_and_save_a_working_file_in_the_built_in_editor() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("notes.txt").click();
    let edit = format!("{}  Edit", icon::PENCIL_SIMPLE);
    wait(&mut harness, "the Edit button", |h| h.query_by_label(&edit).is_some());
    idle(&mut harness);
    // An accessibility click, like a screen reader's, does not depend on where the diff header
    // is laid out in the frame the click arrives.
    harness.get_by_label(&edit).click_accesskit();
    let start = Instant::now();
    while harness.query_by_role_and_label(Role::TextInput, "File contents").is_none() {
        harness.step();
        std::thread::sleep(Duration::from_millis(15));
        let state = harness.state();
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the editor did not open: windows {:?}, busy {:?}, selection {:?}, Edit button shown {}, notice {:?}",
            state.tools.iter().map(|t| t.title()).collect::<Vec<_>>(),
            state.busy,
            state.repo().map(|r| r.selection.clone()),
            harness.query_by_label(&edit).is_some(),
            state.notice.as_ref().map(|n| n.text.clone()),
        );
    }
    settle(&mut harness);

    harness.get_by_role_and_label(Role::TextInput, "File contents").focus();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.get_by_role_and_label(Role::TextInput, "File contents").type_text("rewritten");
    harness.step();
    let save = format!("{}  Save", icon::FLOPPY_DISK);
    wait(&mut harness, "unsaved edits", |h| h.state().tools.iter().any(|t| t.has_unsaved_changes()));
    harness.get_by_label(&save).click();
    wait(&mut harness, "the saved file", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap() == "rewritten");
    wait(&mut harness, "the editor to be clean", |h| h.state().tools.iter().all(|t| !t.has_unsaved_changes()));
}

#[test]
fn the_main_window_stays_usable_while_the_editor_is_open() {
    // As in the Mac app, where the file editor sits in the workspace rather than a sheet, the
    // editor does not block or dim the window behind it.
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    let edit = format!("{}  Edit", icon::PENCIL_SIMPLE);
    wait(&mut harness, "the Edit button", |h| h.query_by_label(&edit).is_some());
    idle(&mut harness);
    harness.get_by_label(&edit).click_accesskit();
    wait(&mut harness, "the editor", |h| h.query_by_role_and_label(Role::TextInput, "File contents").is_some());

    // The diff fills the main area; going back to the history leaves the editor open.
    harness.get_by_label_contains("History").click_accesskit();
    wait(&mut harness, "the history", |h| h.query_by_label("Start the notes").is_some());
    harness.get_all_by_label("Start the notes").next().expect("the first commit's row").click_accesskit();
    wait(&mut harness, "the commit to be selected", |h| {
        h.state().repo().is_some_and(|r| matches!(&r.selection, crate::app::Selection::Commit { .. }))
    });
    assert!(harness.query_by_role_and_label(Role::TextInput, "File contents").is_some(), "the editor stays open");
}

#[test]
fn every_toolbar_button_is_shown_with_its_label_at_a_typical_width() {
    // The toolbar spans the window, so at 1440 points with both sidebars and the Changes panel
    // open every button is on it, labelled, and there is no More menu to hunt through.
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(harness.query_by_label("More").is_none(), "nothing is folded away");
    for label in ["Undo", "Redo", "Fetch", "Publish", "Branch", "Stash", "Pop", "Terminal", "Refresh", "Commands"] {
        assert!(harness.query_by_role_and_label(Role::Button, label).is_some(), "{label} is on the toolbar");
    }
    // A long label sets a button's width, so the buttons are labelled rather than icons alone.
    assert!(harness.get_by_role_and_label(Role::Button, "Commands").rect().width() > 50.0, "buttons keep their labels");
    assert!(harness.query_by_label("Profile: No profile").is_some(), "the profile is on the toolbar");
    // With no remote, Fetch is disabled, and its tooltip says why rather than what it does.
    harness.get_by_label("Fetch").hover();
    wait(&mut harness, "the tooltip", |h| shows(h, "Add a remote to fetch from"));
    assert!(!shows(&harness, "Fetch: Add a remote"), "the label shows on the button, not in the tooltip");
}

#[test]
fn a_narrow_window_shows_every_toolbar_button_as_an_icon() {
    let repo = repository();
    let mut harness = open(repo.path());
    harness.set_size(egui::vec2(900.0, 700.0));
    loaded(&mut harness);
    settle(&mut harness);
    let screen = harness.ctx.content_rect();
    for label in ["Undo", "Redo", "Fetch", "Publish", "Branch", "Stash", "Pop", "Terminal", "Refresh", "Commands"] {
        let button = harness.get_by_role_and_label(Role::Button, label);
        assert!(button.rect().right() <= screen.right(), "{label} is on screen");
    }
    // An icon alone names itself in its tooltip.
    harness.get_by_role_and_label(Role::Button, "Commands").hover();
    wait(&mut harness, "the tooltip", |h| shows(h, "Commands: Command palette"));
}

#[test]
fn publish_with_no_remote_opens_repository_settings_to_add_one() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    // Publish may be in the More menu where the toolbar is narrow.
    toolbar_button(&mut harness, "Publish");
    wait(&mut harness, "repository settings", |h| h.state().tools.iter().any(|t| t.title() == "Repository Settings"));
    assert!(shows(&harness, "Add a remote to publish to"), "a notice says what to do there");
}

/// Chooses what the toolbar's Fetch and Pull button does, from the menu beside it.
fn choose_sync_action(harness: &mut App, name: &str) {
    settle(harness);
    harness.get_by_label("Fetch and Pull options").click();
    wait(harness, "the Fetch and Pull menu", |h| h.query_by_role_and_label(Role::RadioButton, name).is_some());
    harness.get_by_role_and_label(Role::RadioButton, name).click();
    settle(harness);
}

#[test]
fn fetch_and_pull_share_a_button_whose_menu_chooses_the_default() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let button = |h: &App, name: &str| h.query_by_role_and_label(Role::Button, name).is_some();
    assert!(button(&harness, "Fetch") && !button(&harness, "Pull"), "the button fetches at first");

    choose_sync_action(&mut harness, "Pull");
    assert_eq!(harness.state().settings.sync_action, crate::settings::SyncAction::Pull);
    assert!(button(&harness, "Pull") && !button(&harness, "Fetch"), "the button now pulls");

    // The menu shows the current choice selected, and choosing Fetch switches back.
    harness.get_by_label("Fetch and Pull options").click();
    wait(&mut harness, "the menu", |h| h.query_by_role_and_label(Role::RadioButton, "Pull").is_some());
    assert_eq!(harness.get_by_role_and_label(Role::RadioButton, "Pull").accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    harness.get_by_role_and_label(Role::RadioButton, "Fetch").click();
    settle(&mut harness);
    assert_eq!(harness.state().settings.sync_action, crate::settings::SyncAction::Fetch);
    assert!(button(&harness, "Fetch") && !button(&harness, "Pull"));
}

#[test]
fn a_file_diff_takes_the_place_of_the_history() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    // The first commit's row: the inspector names only the selected commit, so this is shown
    // by the history alone.
    let history_shown = |h: &App| h.query_by_label("Start the notes").is_some();
    assert!(history_shown(&harness));

    // Choosing the working tree lists its changes and keeps the history in view.
    harness.state_mut().select_working_tree();
    settle(&mut harness);
    assert!(history_shown(&harness), "no file is open yet");

    // Opening a changed file replaces the history with its diff.
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| h.state().repo().is_some_and(|r| r.diff.is_some() && !r.diff_loading));
    assert!(!history_shown(&harness), "the diff fills the main area");

    // History goes back, with the working tree still selected.
    harness.get_by_label_contains("History").click_accesskit();
    wait(&mut harness, "the history", history_shown);
    assert!(matches!(harness.state().repo().unwrap().selection, crate::app::Selection::WorkingTree));

    // Escape also goes back, and from a commit's file it returns to that commit.
    let head = git(path, &["rev-parse", "HEAD"]);
    harness.state_mut().select_commit(head.clone());
    wait_for_commit_file(&mut harness, "notes.txt");
    harness.get_by_label("notes.txt").click_accesskit();
    wait(&mut harness, "the commit's diff", |h| {
        h.state().repo().is_some_and(|r| matches!(r.selection, crate::app::Selection::Commit { file: Some(_), .. })) && !history_shown(h)
    });
    harness.key_press(Key::Escape);
    wait(&mut harness, "the history", history_shown);
    assert!(
        matches!(&harness.state().repo().unwrap().selection, crate::app::Selection::Commit { hash, file: None } if *hash == head),
        "the commit stays selected"
    );
}

#[test]
fn load_older_history_reads_the_next_page() {
    let dir = temp_dir();
    let path = dir.path();
    git(path, &["init", "-q", "-b", "main"]);
    // One more page's worth of commits than a single load reads, made in one Git process.
    let total = crate::app::PAGE + 20;
    let mut stream = String::new();
    for index in 1..=total {
        let message = format!("Commit number {index}\n");
        stream.push_str(&format!(
            "commit refs/heads/main\ncommitter Test <test@example.invalid> {} +0000\ndata {}\n{message}\n",
            1_000_000_000 + index,
            message.len()
        ));
    }
    let mut import = Command::new("git").args(["fast-import", "--quiet"]).current_dir(path).stdin(Stdio::piped()).spawn().unwrap();
    import.stdin.take().unwrap().write_all(stream.as_bytes()).unwrap();
    assert!(import.wait().unwrap().success());
    let mut harness = open(path);
    loaded(&mut harness);
    let loaded_commits = |h: &App| h.state().snapshot().map(|s| (s.commits.len(), s.has_more_commits));
    assert_eq!(loaded_commits(&harness), Some((crate::app::PAGE, true)));

    // Scrolling to the end of the graph, where the Load older history row is, loads the next
    // page without a click.
    let newest = harness.get_by_label(&format!("Commit number {total}")).rect().center();
    for _ in 0..200 {
        if harness.state().repo().is_some_and(|r| r.history_limit > crate::app::PAGE) {
            break;
        }
        harness.hover_at(newest);
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -4000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    idle(&mut harness);
    wait(&mut harness, "the older commits", |h| loaded_commits(h) == Some((total, false)));
    assert!(shows(&harness, "Commit number 1"), "the oldest commit is listed");
}

#[test]
fn copy_a_github_commit_link_from_the_graph() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "git@github.com:octo/notes.git"]);
    let hash = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Copy GitHub commit link").click();
    settle(&mut harness);
    // The submenu lists each GitHub remote; the sidebar's remote row has the same name.
    harness.query_all(By::new().role(Role::Button).label("origin")).last().expect("the origin menu item").click();
    let expected = format!("https://github.com/octo/notes/commit/{hash}");
    let mut copied = None;
    for _ in 0..5 {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
        if copied.is_some() {
            break;
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

/// The web addresses the interface has asked the browser to open, since they were last cleared.
fn opened_urls() -> Vec<String> {
    crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow().clone())
}

fn clear_opened_urls() {
    crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow_mut().clear());
}

#[test]
fn open_commit_on_github() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/owner/repo.git"]);
    let hash = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Open on GitHub").click();
    settle(&mut harness);
    assert_eq!(opened_urls(), vec![format!("https://github.com/owner/repo/commit/{hash}")]);
}

#[test]
fn open_commit_on_gitlab() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "git@gitlab.com:octo/group/notes.git"]);
    let hash = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Open on GitLab").click();
    settle(&mut harness);
    assert_eq!(opened_urls(), vec![format!("https://gitlab.com/octo/group/notes/-/commit/{hash}")]);
}

#[test]
fn open_file_on_github_from_the_inspector() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/owner/repo.git"]);
    let hash = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.get_by_label("Add a second line").click();
    wait(&mut harness, "the commit's files", |h| h.state().repo().is_some_and(|r| !r.commit_files.is_empty()));
    settle(&mut harness);
    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Open file on GitHub").click();
    settle(&mut harness);
    assert_eq!(opened_urls(), vec![format!("https://github.com/owner/repo/blob/{hash}/notes.txt")]);
}

#[test]
fn no_file_on_github_for_a_file_deleted_in_its_commit() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/owner/repo.git"]);
    git(path, &["rm", "-q", "notes.txt"]);
    git(path, &["commit", "-q", "-m", "Delete the notes"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Delete the notes").click();
    wait(&mut harness, "the commit's files", |h| h.state().repo().is_some_and(|r| !r.commit_files.is_empty()));
    settle(&mut harness);
    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    assert!(has_label(&harness, "File history"), "the file's menu is open");
    assert!(!shows(&harness, "Open file on GitHub"), "a deleted file does not exist in the commit");
}

#[test]
fn github_item_is_left_out_without_a_github_remote() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "mirror", "https://example.com/owner/repo.git"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    assert!(has_label(&harness, "Save as patch"), "the commit's menu is open");
    assert!(!shows(&harness, "Open on GitHub"), "a remote off github.com gives no link");
}

#[test]
fn open_branch_on_github() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/owner/repo.git"]);
    git(path, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(path, &["config", "branch.feature.remote", "origin"]);
    git(path, &["config", "branch.feature.merge", "refs/heads/feature"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Open branch on GitHub").click();
    settle(&mut harness);
    assert_eq!(opened_urls(), vec!["https://github.com/owner/repo/tree/feature".to_string()]);
}

#[test]
fn a_remote_header_opens_its_pull_requests_on_github() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/acme/widgets.git"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.get_by_label(&format!("{}  origin", icon::CLOUD)).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Open on GitHub").click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, &format!("{}  Pull requests", icon::GIT_PULL_REQUEST)).click();
    settle(&mut harness);
    assert_eq!(opened_urls(), vec!["https://github.com/acme/widgets/pulls".to_string()]);
}

#[test]
fn the_palette_opens_the_repository_on_github() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/acme/widgets.git"]);
    let mut harness = open(path);
    loaded(&mut harness);
    clear_opened_urls();

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("open repository on github".into()));
    harness.step();
    harness.key_press(Key::Enter);
    settle(&mut harness);
    assert_eq!(opened_urls(), vec!["https://github.com/acme/widgets".to_string()]);
}

#[test]
fn a_remote_that_is_not_on_github_has_no_open_on_github_menu() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "/srv/archive/widgets.git"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label(&format!("{}  origin", icon::CLOUD)).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Copy fetch URL");
    assert_eq!(harness.query_all(By::new().label_contains("Open on GitHub")).count(), 0, "no GitHub submenu for a local remote");
}

#[test]
fn save_a_commit_as_a_patch_and_apply_it_again() {
    let repo = repository();
    let path = repo.path();
    let folder = temp_dir();
    let patch = folder.path().join("second-line.patch");
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    crate::file_dialog::answer_next(&patch);
    harness.get_by_label_contains("Save as patch").click();
    wait(&mut harness, "the saved patch", |_| patch.exists());
    let saved = std::fs::read_to_string(&patch).unwrap();
    assert!(saved.contains("Subject: [PATCH] Add a second line") && saved.contains("+second"), "{saved}");

    // Take the commit away, then bring its change back from the patch.
    git(path, &["reset", "-q", "--hard", "HEAD~1"]);
    let head = git(path, &["rev-parse", "HEAD"]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::R);
    wait(&mut harness, "the refreshed checkout", |h| h.state().snapshot().and_then(|s| s.head_hash.clone()) == Some(head.clone()));
    idle(&mut harness);
    repository_menu(&mut harness, &folder_name(path), "Apply patch");
    wait(&mut harness, "the Apply patch window", |h| h.state().tools.iter().any(|tool| tool.id() == "apply-patch"));
    crate::file_dialog::answer_next(&patch);
    harness.get_by_role_and_label(Role::Button, "Choose file…").click();
    wait(&mut harness, "the preview", |h| h.query_all_by_label_contains("Applies cleanly").next().is_some());
    // A saved commit is a mailbox patch, which applies as commits by default; this test wants the change back unstaged.
    harness.get_by_role_and_label(Role::RadioButton, "Apply as unstaged changes").click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Apply").click();
    idle(&mut harness);
    wait(&mut harness, "the applied change", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap() == "first\nsecond\n");
    assert!(git(path, &["diff", "--cached", "--name-only"]).is_empty(), "the change stays unstaged");
    assert_eq!(git(path, &["diff", "--name-only"]), "notes.txt");
}

#[test]
fn abort_an_interrupted_merge_from_the_banner() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "notes.txt", b"first\nfrom feature\n", "Change notes on feature");
    git(path, &["switch", "-q", "main"]);
    let head = git(path, &["rev-parse", "HEAD"]);
    // Another tool started the merge; Git stopped with a conflict.
    let merge = Command::new("git").args(["merge", "feature"]).current_dir(path).output().unwrap();
    assert!(!merge.status.success(), "the merge conflicts");
    let mut harness = open(path);
    loaded(&mut harness);

    wait(&mut harness, "the operation banner", |h| h.query_by_label("Abort…").is_some());
    harness.get_by_label("Abort…").click();
    wait(&mut harness, "the abort confirmation", |h| shows(h, "Abort the merge?"));
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Abort").click();
    idle(&mut harness);
    wait(&mut harness, "the merge to end", |h| h.state().snapshot().is_some_and(|s| s.operation.is_none()));
    assert!(!path.join(".git/MERGE_HEAD").exists(), "Git has no merge in progress");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\n");
}

#[test]
fn amend_the_last_commit_with_staged_changes() {
    let repo = repository();
    let path = repo.path();
    let parent = git(path, &["rev-parse", "HEAD~1"]);
    std::fs::write(path.join("forgotten.txt"), "left out\n").unwrap();
    git(path, &["add", "forgotten.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);

    // Choosing amend fills in the last commit's message.
    harness.get_by_role_and_label(Role::CheckBox, "Amend last commit").click();
    let amend = format!("{}  Amend last commit", icon::CHECK_CIRCLE);
    wait(&mut harness, "the amend button", |h| h.query_by_role_and_label(Role::Button, &amend).is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, &amend).click();
    idle(&mut harness);
    wait(&mut harness, "the amended commit", |_| git(path, &["ls-tree", "--name-only", "HEAD"]).contains("forgotten.txt"));
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Add a second line", "the message is kept");
    assert_eq!(git(path, &["rev-parse", "HEAD~1"]), parent, "the commit is replaced, not added to");
    assert!(git(path, &["status", "--porcelain"]).is_empty());
}

#[test]
fn returning_to_the_app_refreshes_even_with_automatic_refresh_off() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.state_mut().settings.auto_refresh = false;
    let focus = |harness: &mut App, focused: bool| {
        harness.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
        harness.run_steps(3);
    };

    focus(&mut harness, false);
    std::thread::sleep(Duration::from_millis(600));
    std::fs::write(path.join("while-away.txt"), "made while NiceGit was in the background\n").unwrap();
    std::thread::sleep(Duration::from_millis(600));
    harness.run_steps(3);
    let listed = |h: &App| h.state().snapshot().is_some_and(|s| s.status.iter().any(|entry| entry.path == "while-away.txt"));
    assert!(!listed(&harness), "nothing refreshes while automatic refresh is off and the app is in the background");

    focus(&mut harness, true);
    wait(&mut harness, "the refresh on return", listed);
}

#[test]
fn settings_change_the_theme_and_diff_options() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    wait(&mut harness, "the Settings window", |h| h.query_by_role_and_label(Role::CheckBox, "Hide whitespace-only changes").is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Diffs").click();
    harness.run_steps(8);
    harness.get_by_role_and_label(Role::CheckBox, "Hide whitespace-only changes").click();
    harness.get_by_role_and_label(Role::CheckBox, "Show diffs side by side").click();
    harness.step();
    harness.get_by_role_and_label(Role::Button, "Appearance").click();
    harness.run_steps(8);
    harness.get_by_label("Light").click();
    harness.run_steps(3);
    let settings = &harness.state().settings;
    assert!(settings.ignore_whitespace && settings.split_diff, "both diff options are on");
    assert_eq!(harness.ctx.theme(), egui::Theme::Light, "the light theme is in use");

    harness.get_by_label("Dark").click();
    harness.run_steps(3);
    assert_eq!(harness.ctx.theme(), egui::Theme::Dark);
}

#[test]
fn filter_references_narrows_the_sidebar() {
    let repo = repository();
    let path = repo.path();
    git(path, &["branch", "release/1.0"]);
    git(path, &["tag", "v1.0"]);
    let mut harness = open(path);
    loaded(&mut harness);
    assert!(harness.query_by_label("release/1.0").is_some() && harness.query_by_label("feature").is_some());

    type_into(&mut harness, "Filter references", "release");
    harness.run_steps(3);
    assert!(harness.query_by_label("release/1.0").is_some(), "the matching branch stays");
    assert!(harness.query_by_label("feature").is_none(), "other branches are hidden");
}

#[test]
fn folder_tree_groups_changed_files_by_folder() {
    let repo = repository();
    let path = repo.path();
    std::fs::create_dir_all(path.join("docs/guide")).unwrap();
    std::fs::write(path.join("docs/guide/start.md"), "start\n").unwrap();
    std::fs::write(path.join("docs/notes.md"), "notes\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    // The path list names each file by its full path.
    assert!(shows(&harness, "docs/guide/start.md"));
    harness.get_by_label("Tree").click();
    harness.run_steps(3);
    assert_eq!(harness.state().settings.file_view, crate::settings::FileView::Tree);
    // The tree lists folders, with files by their own names beneath them.
    assert!(shows(&harness, "guide"), "the nested folder is listed");
    assert!(shows(&harness, "start.md") && !shows(&harness, "docs/guide/start.md"), "files show their own names");
}

#[test]
fn add_a_remote_in_repository_settings() {
    let repo = repository();
    let path = repo.path();
    let remote = temp_dir();
    git(remote.path(), &["init", "-q", "--bare"]);
    let mut harness = open(path);
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(path), "Repository settings");
    let remotes = "Remotes";
    wait(&mut harness, "the Remotes tab", |h| h.query_by_role_and_label(Role::Button, remotes).is_some());
    harness.get_by_role_and_label(Role::Button, remotes).click();
    wait(&mut harness, "the remote form", |h| h.query_by_role_and_label(Role::TextInput, "Remote name").is_some());
    settle(&mut harness);
    type_into(&mut harness, "Remote name", "upstream");
    type_into(&mut harness, "Remote URL", &remote.path().to_string_lossy());
    harness.get_by_label(&format!("{}  Add remote", icon::PLUS)).click();
    idle(&mut harness);
    wait(&mut harness, "the new remote", |_| git(path, &["remote"]).lines().any(|name| name == "upstream"));
    assert_eq!(git(path, &["remote", "get-url", "upstream"]), remote.path().to_string_lossy());
}

#[test]
fn find_in_diff_counts_and_steps_through_matches() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "apple\nfirst\nbanana\napple pie\nsecond\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));
    settle(&mut harness);

    type_into(&mut harness, "Find in diff", "apple");
    wait(&mut harness, "two matches, the first current", |h| shows(h, "1 of 2"));
    // Return in the field moves to the next match, as in the Mac app.
    let enter = |harness: &mut App| {
        harness.get_by_role_and_label(Role::TextInput, "Find in diff").focus();
        harness.step();
        harness.key_press(Key::Enter);
        harness.step();
    };
    enter(&mut harness);
    wait(&mut harness, "the second match", |h| shows(h, "2 of 2"));
    enter(&mut harness);
    wait(&mut harness, "stepping past the last match to wrap to the first", |h| shows(h, "1 of 2"));
    // The buttons step too. The pointer leaves first, so no tooltip is open over the button.
    harness.remove_cursor();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Previous match (Shift+Enter)").click();
    wait(&mut harness, "stepping back to wrap to the last", |h| shows(h, "2 of 2"));
}

#[test]
fn untracked_files_show_their_whole_content_as_added() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("brand-new.txt"), "hello\nworld\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("brand-new.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));
    let added: Vec<String> = harness
        .state()
        .repo()
        .unwrap()
        .diff
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Addition)
        .map(|line| line.text.clone())
        .collect();
    assert_eq!(added, ["+hello", "+world"]);
}

#[test]
fn a_message_draft_stays_with_the_checkout_across_branch_switches() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    type_into(&mut harness, "Commit summary", "Half-written message");
    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Check out").click();
    idle(&mut harness);
    wait(&mut harness, "the switch", |h| h.state().snapshot().is_some_and(|s| s.current_branch == "feature"));
    assert_eq!(harness.state().repo().unwrap().draft.summary, "Half-written message", "the draft belongs to the checkout");
}

#[test]
fn the_inspector_shows_the_whole_commit_message_as_written() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "third\n").unwrap();
    let body = "Explain the change\n\nFirst line of the body,\nwrapped by hand at a short width.\n\n- a list item";
    git(path, &["commit", "-qam", body]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Explain the change").click();
    let expected = "First line of the body,\nwrapped by hand at a short width.\n\n- a list item";
    wait(&mut harness, "the message body", |h| shows(h, expected));
}

#[test]
fn the_status_bar_shows_a_running_action_and_actions_wait_for_it() {
    let repo = repository();
    // With a remote, Fetch is available whenever nothing else is running.
    let remote = temp_dir();
    git(remote.path(), &["init", "-q", "--bare"]);
    git(repo.path(), &["remote", "add", "origin", &remote.path().to_string_lossy()]);
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let disabled = |harness: &App, label: &str| harness.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled();
    assert!(!disabled(&harness, "Fetch"), "Fetch starts out available");

    harness.state_mut().act("Waiting for the test", |_, _| {
        std::thread::sleep(Duration::from_millis(1500));
        Ok(None)
    });
    harness.run_steps(2);
    assert!(shows(&harness, "Waiting for the test…"), "the status bar names the running action");
    assert!(disabled(&harness, "Fetch"), "Fetch waits for the running action");
    idle(&mut harness);
    harness.run_steps(2);
    assert!(!shows(&harness, "Waiting for the test…"));
    assert!(!disabled(&harness, "Fetch"));
}

#[test]
fn copy_reveal_and_open_a_worktree_from_the_sidebar() {
    let repo = repository();
    let path = repo.path();
    let folder = temp_dir();
    let linked = folder.path().join("linked");
    git(path, &["worktree", "add", "-q", "-b", "linked-work", &linked.to_string_lossy()]);
    let linked = std::fs::canonicalize(&linked).unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    // The worktree row comes after the branch of the same name.
    let row = |h: &App| h.get_all_by_label("linked-work").last().expect("the worktree row").rect().center();
    let at = row(&harness);
    harness.hover_at(at);
    harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    settle(&mut harness);
    harness.get_by_label(&format!("{}  Copy path", icon::COPY)).click();
    let mut copied = None;
    for _ in 0..5 {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
    }
    let copied = copied.expect("a copied path");
    assert_eq!(std::fs::canonicalize(&copied).unwrap(), linked);

    // Show in file manager reveals the worktree folder.
    harness.hover_at(row(&harness));
    let at = row(&harness);
    harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    settle(&mut harness);
    harness.get_by_label(&format!("{}  Show in file manager", icon::FOLDER)).click();
    harness.run_steps(2);
    let revealed = crate::ui::changes::REVEALED.with(|revealed| revealed.borrow().clone());
    assert_eq!(revealed.iter().map(|path| std::fs::canonicalize(path).unwrap()).collect::<Vec<_>>(), std::slice::from_ref(&linked));

    // Clicking the row opens that checkout in its own tab.
    let at = row(&harness);
    harness.hover_at(at);
    harness.get_all_by_label("linked-work").last().unwrap().click();
    wait(&mut harness, "the linked checkout", |h| {
        h.state().repo().is_some_and(|r| std::fs::canonicalize(&r.path).ok().as_deref() == Some(linked.as_path()))
    });
    assert_eq!(harness.state().repos.len(), 2, "the first checkout stays open in its tab");
}

#[test]
fn undo_a_merge_from_the_toolbar() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"side\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(&mut harness, "the merge confirmation", |h| shows(h, "Merge feature into main?"));
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Merge").click();
    idle(&mut harness);
    wait(&mut harness, "the merge", |_| git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count() == 3);

    toolbar_button(&mut harness, "Undo");
    wait(&mut harness, "the undo confirmation", |h| h.state().dialog.is_some());
    settle(&mut harness);
    harness.get_all_by_label("Undo").last().expect("confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "the branch back where it was", |_| git(path, &["rev-parse", "HEAD"]) == before);
    assert!(!path.join("side.txt").exists(), "the merged file is gone with the merge");
}

#[test]
fn create_a_branch_from_a_stash_in_the_sidebar_menu() {
    let repo = repository();
    let path = repo.path();
    let base = git(path, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("notes.txt"), "first\nsecond\nstashed\n").unwrap();
    git(path, &["stash", "push", "-q", "-m", "Draft changes"]);
    commit_file(path, "other.txt", b"other\n", "Move on");
    let mut harness = open(path);
    loaded(&mut harness);
    // The graph draws stashes by default too; this test is about the sidebar's rows.
    harness.state_mut().settings.show_stashes = false;
    settle(&mut harness);

    harness.get_by_label_contains("Draft changes").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Create branch from stash").click();
    wait(&mut harness, "the branch from stash dialog", |h| h.query_by_role_and_label(Role::TextInput, "Branch name").is_some());
    type_into(&mut harness, "Branch name", "from-stash");
    harness.get_by_label("Create branch").click();
    idle(&mut harness);

    assert_eq!(git(path, &["branch", "--show-current"]), "from-stash", "the new branch is checked out");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), base, "it is made at the commit the stash was made on");
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\nstashed\n", "the stash is applied");
    assert!(git(path, &["stash", "list"]).is_empty(), "the applied stash is removed");
}

#[test]
fn stash_only_the_ticked_files_then_preview_the_stash() {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "other.txt", b"other\n", "Add another file");
    std::fs::write(path.join("notes.txt"), "stash me\n").unwrap();
    std::fs::write(path.join("other.txt"), "keep me\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label_contains("Manage stashes").click();
    wait(&mut harness, "the stash window", |h| h.query_by_role_and_label(Role::CheckBox, "other.txt").is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::CheckBox, "other.txt").click();
    harness.run_steps(2);
    harness.get_by_label_contains("Stash 1 file").click();
    idle(&mut harness);
    wait(&mut harness, "the stash", |_| !git(path, &["stash", "list"]).is_empty());
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\n", "the ticked file is stashed");
    assert_eq!(std::fs::read_to_string(path.join("other.txt")).unwrap(), "keep me\n", "the unticked file is untouched");

    // Selecting the stash in the sidebar previews its changes.
    harness.state_mut().tools.clear();
    let stash = git(path, &["stash", "list", "--format=%gs"]);
    wait(&mut harness, "the stash row", |h| h.query_by_label(&stash).is_some());
    harness.get_by_label(&stash).click();
    wait(&mut harness, "the stash preview", |h| {
        h.state().repo().and_then(|r| r.diff.as_ref()).is_some_and(|d| d.lines.iter().any(|line| line.text == "+stash me"))
    });
}

#[test]
fn interactive_rebase_drops_a_commit_through_its_window() {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "keep.txt", b"keep\n", "Keep this commit");
    commit_file(path, "mistake.txt", b"oops\n", "Drop this commit");
    commit_file(path, "also.txt", b"also\n", "Keep this one too");
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Interactive rebase from here").click();
    let action = "Action for Drop this commit";
    wait(&mut harness, "the rebase plan", |h| h.query_by_role_and_label(Role::ComboBox, action).is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::ComboBox, action).click();
    settle(&mut harness);
    harness.get_all_by_label("Drop").last().expect("the Drop choice").click();
    settle(&mut harness);
    harness.get_by_label("Rewrite commits").click();
    if harness.query_by_role_and_label(Role::Button, "Rewrite").is_some() {
        harness.get_by_role_and_label(Role::Button, "Rewrite").click();
    }
    idle(&mut harness);
    wait(&mut harness, "the rewritten history", |_| !git(path, &["log", "--format=%s"]).contains("Drop this commit"));
    let log = git(path, &["log", "--format=%s"]);
    assert!(log.starts_with("Keep this one too\nKeep this commit\nAdd a second line"), "{log}");
    assert!(!path.join("mistake.txt").exists());
}

/// A repository with three commits on main, "first", "second", and "third", each adding a file.
fn three_commits() -> tempfile::TempDir {
    let dir = temp_dir();
    let path = dir.path();
    git(path, &["init", "-q", "-b", "main"]);
    for (key, value) in
        [("user.name", "Test"), ("user.email", "test@example.invalid"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
    {
        git(path, &["config", key, value]);
    }
    commit_file(path, "a.txt", b"a\n", "first");
    commit_file(path, "b.txt", b"b\n", "second");
    commit_file(path, "c.txt", b"c\n", "third");
    dir
}

/// Opens the message editor for the commit with `subject`, from its graph menu.
fn open_edit_message(harness: &mut App, subject: &str) {
    harness.get_by_label(subject).click_secondary();
    settle(harness);
    harness.get_by_label_contains("Edit message").click();
    wait(harness, "the message editor", |h| h.state().tools.iter().any(|t| t.title() == "Edit commit message"));
}

/// Replaces the text of the reworded commit's message field with `text`.
fn reword_message(harness: &mut App, subject: &str, text: &str) {
    let field = format!("Message for {subject}");
    wait(harness, "the message field", |h| h.query_by_role_and_label(Role::TextInput, &field).is_some());
    harness.get_by_role_and_label(Role::TextInput, &field).focus();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.get_by_role_and_label(Role::TextInput, &field).type_text(text);
    harness.step();
}

#[test]
fn edit_message_rewords_an_older_commit() {
    let repo = three_commits();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    open_edit_message(&mut harness, "second");
    reword_message(&mut harness, "second", "second, reworded");
    wait(&mut harness, "the apply button", |h| {
        h.query_by_role_and_label(Role::Button, "Rewrite commits").is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    harness.get_by_role_and_label(Role::Button, "Rewrite commits").click();
    idle(&mut harness);
    wait(&mut harness, "the reworded history", |_| git(path, &["log", "--format=%s"]).contains("second, reworded"));
    assert_eq!(git(path, &["log", "--format=%s"]), "third\nsecond, reworded\nfirst");
    assert!(git(path, &["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn edit_message_rewords_the_root_commit() {
    let repo = three_commits();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    open_edit_message(&mut harness, "first");
    reword_message(&mut harness, "first", "first, reworded");
    wait(&mut harness, "the apply button", |h| {
        h.query_by_role_and_label(Role::Button, "Rewrite commits").is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    harness.get_by_role_and_label(Role::Button, "Rewrite commits").click();
    idle(&mut harness);
    wait(&mut harness, "the reworded root", |_| git(path, &["log", "--format=%s"]).contains("first, reworded"));
    assert_eq!(git(path, &["log", "--format=%s"]), "third\nsecond\nfirst, reworded");
    assert!(git(path, &["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn edit_message_refuses_a_commit_from_another_branch() {
    let repo = three_commits();
    let path = repo.path();
    // A side branch adds a commit on top of main's tip; main then moves on without it.
    git(path, &["checkout", "-q", "-b", "side"]);
    commit_file(path, "side.txt", b"side\n", "side work");
    git(path, &["checkout", "-q", "main"]);
    commit_file(path, "d.txt", b"d\n", "fourth");
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("side work").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Edit message").click();
    wait(&mut harness, "the refusal", |h| shows(h, "is not part of main's history"));
    settle(&mut harness);
    assert!(
        harness.query_by_role_and_label(Role::Button, "Rewrite commits").is_some_and(|b| b.accesskit_node().is_disabled()),
        "there is no enabled apply button"
    );
    assert_eq!(git(path, &["rev-parse", "HEAD"]), before, "nothing is rewritten");
}

/// Stages a change to `a.txt`, the file of the first commit in `three_commits`, adding a line.
fn stage_fix_to_first_commit(path: &Path) {
    std::fs::write(path.join("a.txt"), "a\nfixed\n").unwrap();
    git(path, &["add", "--", "a.txt"]);
}

/// Right-clicks the commit with `subject` and chooses Fix up, then confirms it.
fn fix_up_commit(harness: &mut App, subject: &str) {
    harness.get_by_label(subject).click_secondary();
    settle(harness);
    harness.get_by_label_contains("Fix up with staged changes").click();
    wait(harness, "the fix up confirmation", |h| shows(h, &format!("Fix up “{subject}”?")));
    settle(harness);
    harness.get_by_role_and_label(Role::Button, "Fix up").click();
}

#[test]
fn fix_up_folds_staged_changes_into_an_older_commit() {
    let repo = three_commits();
    let path = repo.path();
    stage_fix_to_first_commit(path);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    fix_up_commit(&mut harness, "first");
    idle(&mut harness);
    wait(&mut harness, "the rewritten history", |_| git(path, &["rev-parse", "HEAD"]) != before);
    assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "3", "no commit was added");
    assert_eq!(git(path, &["log", "--format=%s"]), "third\nsecond\nfirst", "the subjects are unchanged");
    assert_eq!(git(path, &["show", "HEAD~2:a.txt"]), "a\nfixed", "the oldest commit holds the change");
    assert!(git(path, &["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn fix_up_is_disabled_with_unstaged_changes() {
    let repo = three_commits();
    let path = repo.path();
    stage_fix_to_first_commit(path);
    std::fs::write(path.join("c.txt"), "c\nnot staged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("first").click_secondary();
    settle(&mut harness);
    let item = harness.get_by_label_contains("Fix up with staged changes");
    assert!(item.accesskit_node().is_disabled(), "the item is disabled while unstaged changes remain");
    item.click();
    settle(&mut harness);
    assert!(harness.state().dialog.is_none(), "a disabled item opens no confirmation");
    assert_eq!(git(path, &["log", "--format=%s"]), "third\nsecond\nfirst", "nothing was rewritten");
}

/// Right-clicks the commit with `subject` and chooses Commit staged changes as fixup.
fn commit_fixup_from_menu(harness: &mut App, subject: &str) {
    harness.get_by_label(subject).click_secondary();
    settle(harness);
    harness.get_by_label_contains("Commit staged changes as fixup").click();
}

#[test]
fn commit_staged_changes_as_fixup_from_the_graph_menu() {
    let repo = three_commits();
    let path = repo.path();
    stage_fix_to_first_commit(path);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    commit_fixup_from_menu(&mut harness, "first");
    idle(&mut harness);
    wait(&mut harness, "the fixup commit", |_| git(path, &["rev-parse", "HEAD"]) != before);
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "fixup! first", "the fixup commit is at the top");
    assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "4", "one commit was added");
    assert!(git(path, &["status", "--porcelain"]).is_empty(), "the working tree is clean");
    wait(&mut harness, "the fixup commit in the graph", |h| shows(h, "fixup! first"));
}

#[test]
fn commit_as_fixup_is_disabled_without_staged_changes() {
    let repo = three_commits();
    let path = repo.path();
    std::fs::write(path.join("c.txt"), "c\nnot staged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("first").click_secondary();
    settle(&mut harness);
    let item = harness.get_by_label_contains("Commit staged changes as fixup");
    assert!(item.accesskit_node().is_disabled(), "the item is disabled without staged changes");
    item.click();
    settle(&mut harness);
    assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "3", "no commit was made");
}

#[test]
fn apply_fixups_moves_a_fixup_commit_and_rewrites_it_into_its_target() {
    let repo = three_commits();
    let path = repo.path();
    // A fixup for "second" lands on top of "third", where autosquash needs it moved.
    commit_file(path, "b.txt", b"b\nfixed\n", "fixup! second");
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("first").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Interactive rebase from here").click();
    let apply = "Apply fixups";
    wait(&mut harness, "the apply fixups button", |h| {
        h.query_by_role_and_label(Role::Button, apply).is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    harness.get_by_role_and_label(Role::Button, apply).click();
    settle(&mut harness);
    assert!(shows(&harness, "Applied 1 fixup or squash commit"), "the window reports the fixup it applied");

    wait(&mut harness, "the rewrite button", |h| {
        h.query_by_role_and_label(Role::Button, "Rewrite commits").is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    harness.get_by_role_and_label(Role::Button, "Rewrite commits").click();
    idle(&mut harness);
    wait(&mut harness, "the rewritten history", |_| git(path, &["log", "--format=%s"]) == "third\nsecond\nfirst");
    assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "3", "the fixup was folded into second");
    assert!(git(path, &["status", "--porcelain"]).is_empty(), "the working tree is clean");
}

#[test]
fn undo_after_fix_up_restores_the_staged_changes() {
    let repo = three_commits();
    let path = repo.path();
    stage_fix_to_first_commit(path);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    fix_up_commit(&mut harness, "first");
    idle(&mut harness);
    wait(&mut harness, "the rewritten history", |_| git(path, &["rev-parse", "HEAD"]) != before);

    toolbar_button(&mut harness, "Undo");
    wait(&mut harness, "the undo confirmation", |h| h.state().dialog.is_some());
    settle(&mut harness);
    harness.get_all_by_label("Undo").last().expect("confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "the original commits", |_| git(path, &["rev-parse", "HEAD"]) == before);
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "a.txt", "the folded change is staged again");
}

#[test]
fn an_idle_repository_does_not_keep_refreshing_itself() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    // Let the opening load's own file activity pass.
    std::thread::sleep(Duration::from_millis(600));
    harness.run_steps(3);
    idle(&mut harness);
    let loads = harness.state().repo().unwrap().generation;

    // Showing a diff reads files, which Linux reports as file events. NiceGit's own reads must
    // not look like outside changes, or each one starts a refresh.
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        harness.step();
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(harness.state().repo().unwrap().generation, loads, "no refresh happened while nothing changed");
}

#[test]
fn filter_loaded_commits_by_message() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(harness.query_by_label("Start the notes").is_some());

    type_into(&mut harness, "Filter loaded commits", "second");
    harness.run_steps(3);
    assert!(harness.query_by_label("Add a second line").is_some(), "the matching commit stays");
    assert!(harness.query_by_label("Start the notes").is_none(), "other commits are hidden");
}

#[test]
fn command_f_moves_to_find_in_diff() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));

    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    wait(&mut harness, "the find field to take focus", |h| {
        h.get_by_role_and_label(Role::TextInput, "Find in diff").accesskit_node().is_focused()
    });

    // The focused field takes typed text; the one deleted line "second" is the only match.
    harness.event(egui::Event::Text("second".into()));
    wait(&mut harness, "the typed text in the find field", |h| h.state().repo().is_some_and(|r| r.diff_options.find.query == "second"));
    wait(&mut harness, "the match count for the typed text", |h| h.query_by_label("1 of 1").is_some());
}

/// The review of a file loads in the background, and once it has, the staging hint appears above
/// the find field. The field keeps its focus through that change, so typed text still lands in it.
#[test]
fn find_field_keeps_focus_when_the_review_loads_after_it() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| diff_has_changes(h) == Some(true));

    // The review is still on its way when the find field takes focus.
    {
        let state = harness.state_mut().repo_mut().expect("repository");
        state.review = None;
        state.line_map = None;
    }
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    wait(&mut harness, "the find field to take focus", |h| {
        h.get_by_role_and_label(Role::TextInput, "Find in diff").accesskit_node().is_focused()
    });

    let review = nicegit_core::GitClient::new().file_review("notes.txt", false, path).expect("review");
    harness.state_mut().repo_mut().expect("repository").review = Some(crate::tools::Task::ready(Ok(review)));
    wait(&mut harness, "the staging hint", |h| shows(h, "Press + beside a line"));
    assert!(
        harness.get_by_role_and_label(Role::TextInput, "Find in diff").accesskit_node().is_focused(),
        "the find field kept its focus when the staging hint appeared above it"
    );

    harness.event(egui::Event::Text("second".into()));
    wait(&mut harness, "the match count for the typed text", |h| h.query_by_label("1 of 1").is_some());
}

#[test]
fn publish_a_branch_through_its_dialog() {
    let repo = repository();
    let path = repo.path();
    let remote = temp_dir();
    git(remote.path(), &["init", "-q", "--bare"]);
    git(path, &["remote", "add", "origin", &remote.path().to_string_lossy()]);
    let mut harness = open(path);
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(path), "Publish branch");
    wait(&mut harness, "the publish dialog", |h| shows(h, "Push main to a remote and track it there."));
    // The toolbar has a Publish button too; the dialog's is drawn last.
    harness.query_all(By::new().role(Role::Button).label("Publish")).last().expect("the dialog's Publish").click();
    idle(&mut harness);
    wait(&mut harness, "the upstream", |_| {
        Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "main@{upstream}"])
            .current_dir(path)
            .output()
            .is_ok_and(|o| o.status.success())
    });
    assert_eq!(git(path, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "origin/main");
    assert_eq!(git(remote.path(), &["rev-parse", "main"]), git(path, &["rev-parse", "main"]), "the remote has the branch");
}

#[test]
fn drag_a_branch_onto_the_current_branch_to_rebase_onto_it() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"from feature\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);

    let from = harness.get_all_by_label("feature").next().expect("feature row").rect().center();
    let to = harness.get_all_by_label("main").next().expect("main row").rect().center();
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    for step in 1..=6 {
        harness.hover_at(from + (to - from) * (step as f32 / 6.0));
        harness.step();
    }
    harness.drop_at(to);
    harness.step();
    wait(&mut harness, "the merge or rebase choice", |h| shows(h, "Integrate feature"));
    harness.get_by_label(&format!("{}  Rebase…", icon::GIT_PULL_REQUEST)).click();
    wait(&mut harness, "the rebase confirmation", |h| shows(h, "Rebase main onto feature?"));
    harness.get_by_role_and_label(Role::Button, "Rebase").click();
    idle(&mut harness);
    wait(&mut harness, "the rebase", |_| {
        Command::new("git").args(["merge-base", "--is-ancestor", "feature", "main"]).current_dir(path).status().is_ok_and(|s| s.success())
    });
    assert_eq!(git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count(), 2, "history stays linear");
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Add a second line", "main's own commit is replayed on top");
}

/// A bare repository holding `path`'s main branch, which `path` tracks as origin.
pub(crate) fn publish_to_bare(path: &Path) -> tempfile::TempDir {
    let remote = temp_dir();
    // Clones of it check out main, whatever this machine's default branch name is.
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(path, &["remote", "add", "origin", &remote.path().to_string_lossy()]);
    git(path, &["push", "-q", "-u", "origin", "main"]);
    remote
}

#[test]
fn fetch_one_remote_from_its_sidebar_header() {
    let repo = repository();
    let path = repo.path();
    let origin = publish_to_bare(path);
    let upstream = temp_dir();
    git(upstream.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(path, &["remote", "add", "upstream", &upstream.path().to_string_lossy()]);
    git(path, &["push", "-q", "upstream", "main"]);
    let first = git(path, &["rev-parse", "main"]);
    // Another clone pushes a new commit to each remote.
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &origin.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "origin.txt", b"on origin\n", "On origin");
    git(&clone, &["push", "-q", "origin", "main"]);
    commit_file(&clone, "upstream.txt", b"on upstream\n", "On upstream");
    git(&clone, &["push", "-q", &upstream.path().to_string_lossy(), "main"]);
    let upstream_head = git(&clone, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label(&format!("{}  upstream", icon::CLOUD)).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Fetch upstream").click();
    idle(&mut harness);

    wait(&mut harness, "the upstream fetch", |_| git(path, &["rev-parse", "refs/remotes/upstream/main"]) == upstream_head);
    assert_eq!(git(path, &["rev-parse", "refs/remotes/origin/main"]), first, "origin was not fetched");
}

#[test]
fn undo_a_pull_from_the_toolbar() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    // Someone else pushes a commit.
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"from the other clone\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    let theirs = git(&clone, &["rev-parse", "HEAD"]);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    choose_sync_action(&mut harness, "Pull");
    toolbar_button(&mut harness, "Pull");
    idle(&mut harness);
    wait(&mut harness, "the pull", |_| git(path, &["rev-parse", "HEAD"]) == theirs);

    toolbar_button(&mut harness, "Undo");
    wait(&mut harness, "the undo confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Undo").last().expect("the confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "the branch back before the pull", |_| git(path, &["rev-parse", "HEAD"]) == before);
    assert!(!path.join("theirs.txt").exists(), "the pulled file goes with the pull");
}

#[test]
fn pull_rebase_from_the_fetch_and_pull_menu_keeps_history_linear() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    // Someone else pushes a commit, and this checkout commits its own, so the branch has diverged.
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"from the other clone\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    let theirs = git(&clone, &["rev-parse", "HEAD"]);
    commit_file(path, "mine.txt", b"from this checkout\n", "Local work");
    let mut harness = open(path);
    loaded(&mut harness);

    settle(&mut harness);
    harness.get_by_label("Fetch and Pull options").click();
    wait(&mut harness, "the Fetch and Pull menu", |h| h.query_by_role_and_label(Role::Button, "Pull (rebase)").is_some());
    harness.get_by_role_and_label(Role::Button, "Pull (rebase)").click();
    idle(&mut harness);
    wait(&mut harness, "the rebased pull", |_| git(path, &["rev-parse", "HEAD^"]) == theirs);

    assert_eq!(git(path, &["rev-list", "--merges", "--count", "HEAD"]), "0", "the history stays linear");
    assert!(path.join("theirs.txt").exists(), "the upstream's commit is in the checkout");
    assert!(path.join("mine.txt").exists(), "the local commit is kept");
    assert!(!harness.state().notice.as_ref().is_some_and(|notice| notice.is_error), "the rebase did not fail");
}

#[test]
fn pull_follows_the_rebase_setting_in_git_config_by_default() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"from the other clone\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    let theirs = git(&clone, &["rev-parse", "HEAD"]);
    commit_file(path, "mine.txt", b"from this checkout\n", "Local work");
    // The repository asks for rebasing, which the default Pull setting follows.
    git(path, &["config", "pull.rebase", "true"]);
    let mut harness = open(path);
    loaded(&mut harness);

    choose_sync_action(&mut harness, "Pull");
    toolbar_button(&mut harness, "Pull");
    idle(&mut harness);
    wait(&mut harness, "the rebased pull", |_| git(path, &["rev-parse", "HEAD^"]) == theirs);
    assert_eq!(git(path, &["rev-list", "--merges", "--count", "HEAD"]), "0", "the history stays linear");
}

#[test]
fn publish_a_branch_from_the_command_palette() {
    let repo = repository();
    let path = repo.path();
    let remote = temp_dir();
    git(remote.path(), &["init", "-q", "--bare"]);
    git(path, &["remote", "add", "origin", &remote.path().to_string_lossy()]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("publish".into()));
    wait(&mut harness, "the publish command", |h| h.query_all_by_label_contains("Publish branch").next().is_some());
    harness.key_press(Key::Enter);
    wait(&mut harness, "the publish dialog", |h| shows(h, "Push main to a remote and track it there."));
    harness.query_all(By::new().role(Role::Button).label("Publish")).last().expect("the dialog's Publish").click();
    idle(&mut harness);
    wait(&mut harness, "the published branch", |_| {
        Command::new("git").args(["rev-parse", "--verify", "-q", "main"]).current_dir(remote.path()).status().is_ok_and(|s| s.success())
    });
    assert_eq!(git(path, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "origin/main");
}

#[test]
fn search_files_in_a_commit_then_open_blame_at_a_match() {
    let repo = repository();
    let path = repo.path();
    // The working file no longer has the text; only the commit does.
    std::fs::write(path.join("notes.txt"), "rewritten\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Start the notes").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Search files in this commit").click();
    wait(&mut harness, "the search window", |h| h.query_by_role_and_label(Role::TextInput, "Text in files").is_some());
    type_into(&mut harness, "Text in files", "first");
    harness.key_press(Key::Enter);
    let blame = format!("{}  Blame", icon::USER);
    wait(&mut harness, "a match", |h| h.query_by_label(&blame).is_some());
    assert!(shows(&harness, "notes.txt"), "the match is in the commit's notes.txt");

    harness.get_all_by_label(&blame).next().unwrap().click_accesskit();
    wait(&mut harness, "blame at the match", |h| {
        h.state().tools.iter().any(|t| t.title().contains("notes.txt") && t.id().contains("blame"))
    });
}

#[test]
fn check_out_a_submodule_at_its_recorded_commit() {
    let library = repository();
    let repo = repository();
    let path = repo.path();
    let add = Command::new("git")
        .args(["-c", "protocol.file.allow=always", "submodule", "add", "-q"])
        .arg(library.path())
        .arg("library")
        .current_dir(path)
        .output()
        .unwrap();
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    git(path, &["commit", "-qm", "Add the library"]);
    let recorded = git(path, &["rev-parse", "HEAD:library"]);
    // The submodule's checkout moves away from the commit the superproject records.
    let checkout = path.join("library");
    git(&checkout, &["config", "user.name", "Test"]);
    git(&checkout, &["config", "user.email", "test@example.invalid"]);
    git(&checkout, &["checkout", "-q", "HEAD~1"]);
    assert_ne!(git(&checkout, &["rev-parse", "HEAD"]), recorded);
    let mut harness = open(path);
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(path), "Submodules");
    let button = format!("{}  Check out recorded commit", icon::GIT_COMMIT);
    wait(&mut harness, "the submodule", |h| {
        h.query_by_role_and_label(Role::Button, &button).is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    harness.get_by_role_and_label(Role::Button, &button).click_accesskit();
    idle(&mut harness);
    wait(&mut harness, "the recorded commit", |_| git(&checkout, &["rev-parse", "HEAD"]) == recorded);
}

/// Without a .gitmodules file a refresh skips the submodule listing, so the sidebar shows no
/// submodule section. Adding the file brings the listing back on the next refresh.
#[test]
fn a_repository_without_gitmodules_runs_no_submodule_listing() {
    let repo = repository();
    let path = repo.path();
    let target = path.canonicalize().unwrap();
    let listed = || {
        let listings = crate::app::SUBMODULE_LISTINGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        listings.iter().any(|listing| listing.canonicalize().is_ok_and(|listed| listed == target))
    };
    let mut harness = open(path);
    loaded(&mut harness);
    idle(&mut harness);
    settle(&mut harness);

    let submodules = harness.state().repo().and_then(|r| r.submodules.as_ref()).and_then(|task| task.peek());
    assert!(submodules.is_some_and(|list| list.is_empty()), "no submodules are listed");
    assert!(!shows(&harness, "SUBMODULES"), "the sidebar shows no submodule section");
    assert!(!listed(), "no listing ran without a .gitmodules file");

    std::fs::write(path.join(".gitmodules"), "").unwrap();
    harness.state_mut().load(false);
    wait(&mut harness, "the submodule listing to run", |_| listed());
}

#[test]
fn the_inspector_shows_a_verified_signature() {
    let repo = repository();
    let path = repo.path();
    let keys = temp_dir();
    let key = keys.path().join("signing");
    let Ok(made) = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"]).arg(&key).output() else {
        eprintln!("ssh-keygen is not installed; skipping");
        return;
    };
    assert!(made.status.success());
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let allowed = keys.path().join("allowed_signers");
    std::fs::write(&allowed, format!("test@example.invalid {public}")).unwrap();
    git(path, &["config", "gpg.format", "ssh"]);
    git(path, &["config", "user.signingkey", &key.to_string_lossy().replace('\\', "/")]);
    git(path, &["config", "gpg.ssh.allowedSignersFile", &allowed.to_string_lossy().replace('\\', "/")]);
    std::fs::write(path.join("signed.txt"), "signed\n").unwrap();
    git(path, &["add", "signed.txt"]);
    let empty = keys.path().join("empty-config");
    std::fs::write(&empty, "").unwrap();
    let signed = Command::new("git")
        .args(["commit", "-q", "-S", "-m", "A signed commit"])
        .current_dir(path)
        .env("GIT_CONFIG_GLOBAL", &empty)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(signed.status.success(), "{}", String::from_utf8_lossy(&signed.stderr));
    // NiceGit checks signatures with the user's own Git settings, as Git does.
    if !Command::new("git").args(["log", "-1", "--format=%G?"]).current_dir(path).output().unwrap().status.success() {
        eprintln!("Git cannot check signatures with this machine's settings; skipping");
        return;
    }
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("A signed commit").click();
    wait(&mut harness, "the signature line", |h| shows(h, "Verified signature"));
}

#[test]
fn the_inspector_lists_the_branches_and_first_tag_that_contain_a_commit() {
    let repo = repository();
    let path = repo.path();
    // `feature` was made at the first commit, so main and feature both contain it.
    git(path, &["tag", "v1.0", "HEAD~1"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Start the notes").click();
    wait(&mut harness, "the branches that contain the commit", |h| shows(h, "main, feature"));
    wait(&mut harness, "the first tag that contains the commit", |h| shows(h, "First tag") && shows(h, "v1.0"));
    assert!(!shows(&harness, "Not on any branch"), "the commit is on branches");
}

#[test]
fn drag_a_graph_label_onto_the_current_row_to_rebase_onto_it() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "side.txt", b"from feature\n", "Work on the feature");
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);

    let from = harness.get_by_label("Branch label feature").rect().center();
    let to = harness.get_by_label("Add a second line").rect().center();
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    for step in 1..=6 {
        harness.hover_at(from + (to - from) * (step as f32 / 6.0));
        harness.step();
    }
    harness.drop_at(to);
    harness.step();
    wait(&mut harness, "the merge or rebase choice", |h| shows(h, "Integrate feature"));
    harness.get_by_label(&format!("{}  Rebase…", icon::GIT_PULL_REQUEST)).click();
    wait(&mut harness, "the rebase confirmation", |h| shows(h, "Rebase main onto feature?"));
    harness.get_by_role_and_label(Role::Button, "Rebase").click();
    idle(&mut harness);
    wait(&mut harness, "the rebase", |_| {
        Command::new("git").args(["merge-base", "--is-ancestor", "feature", "main"]).current_dir(path).status().is_ok_and(|s| s.success())
    });
    assert_eq!(git(path, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count(), 2, "history stays linear");
}

/// Moves the pointer down the diff until a run of changed lines shows `button`, as a person
/// hovering the change would. The sweep starts once the lines are stageable and the layout has
/// settled, and it reads the find field's position at each step.
pub(crate) fn hover_change_until(harness: &mut App, button: &str) {
    wait_for_stageable_lines(harness);
    for step in 0..120 {
        let field = harness.get_by_label("Find in diff").rect();
        harness.hover_at(egui::pos2(field.center().x + 120.0, field.bottom() + 8.0 + step as f32 * 5.0));
        harness.run_steps(2);
        if harness.query_all_by_label(button).next().is_some() {
            return;
        }
    }
    panic!("no change showed {button}");
}

#[test]
fn a_change_in_the_diff_can_be_staged_or_discarded_on_its_own_and_the_discard_undone() {
    let repo = repository();
    let path = repo.path();
    let original: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    commit_file(path, "long.txt", original.as_bytes(), "Add a long file");
    let edited = original.replace("line 3\n", "three\n").replace("line 28\n", "twenty-eight\n");
    std::fs::write(path.join("long.txt"), &edited).unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("long.txt").click();
    wait_for_stageable_lines(&mut harness);

    // Stage the first change alone.
    hover_change_until(&mut harness, "Stage this change");
    // Two runs of changes now show their own Stage buttons; the first change is the topmost.
    harness
        .get_all_by_label("Stage this change")
        .min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .expect("the first change's Stage button")
        .click();
    idle(&mut harness);
    // The test helper trims Git's output, so the staged text is compared without its last newline.
    let staged = original.replace("line 3\n", "three\n");
    wait(&mut harness, "the first change staged", |_| git(path, &["show", ":long.txt"]) == staged.trim_end());
    assert_eq!(std::fs::read_to_string(path.join("long.txt")).unwrap(), edited, "staging leaves the file as it was");

    // Discard the other change after confirming, then undo the discard.
    hover_change_until(&mut harness, "Discard this change");
    harness.get_all_by_label("Discard this change").next().expect("the Discard button").click();
    wait(&mut harness, "the confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Discard").last().expect("the confirm button").click();
    idle(&mut harness);
    let discarded = original.replace("line 3\n", "three\n");
    wait(&mut harness, "the change discarded", |_| std::fs::read_to_string(path.join("long.txt")).unwrap() == discarded);
    wait(&mut harness, "Undo discard", |h| h.query_all_by_label_contains("Undo discard").next().is_some());
    harness.get_by_label_contains("Undo discard").click();
    idle(&mut harness);
    wait(&mut harness, "the change restored", |_| std::fs::read_to_string(path.join("long.txt")).unwrap() == edited);
}

#[test]
fn every_run_of_changed_lines_shows_its_stage_button_without_hovering() {
    let repo = repository();
    let path = repo.path();
    let original: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    commit_file(path, "long.txt", original.as_bytes(), "Add a long file");
    let edited = original.replace("line 3\n", "three\n").replace("line 35\n", "thirty-five\n");
    std::fs::write(path.join("long.txt"), &edited).unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("long.txt").click();
    wait_for_stageable_lines(&mut harness);

    // Both runs of changed lines show their Stage button, with the pointer nowhere near them.
    wait(&mut harness, "a Stage button on each change", |h| h.query_all_by_label("Stage this change").count() == 2);

    // Stage the second change alone, by its own button.
    let second = harness
        .get_all_by_label("Stage this change")
        .max_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .expect("the second change's Stage button");
    second.click();
    idle(&mut harness);
    let staged = original.replace("line 35\n", "thirty-five\n");
    wait(&mut harness, "only the second change staged", |_| git(path, &["show", ":long.txt"]) == staged.trim_end());
    assert_eq!(std::fs::read_to_string(path.join("long.txt")).unwrap(), edited, "staging leaves the file as it was");
}

/// Waits until the open change's lines can be staged: its diff and review have both loaded for
/// the diff now shown, and the find field has stopped moving, so the layout is settled.
pub(crate) fn wait_for_stageable_lines(harness: &mut App) {
    wait(harness, "lines to be stageable", |h| {
        h.state().repo().is_some_and(|r| r.diff_options.selectable && !r.diff_loading && !r.review_loading)
    });
    let last = std::cell::Cell::new(None::<egui::Rect>);
    let still = std::cell::Cell::new(0u32);
    wait(harness, "the diff's layout to settle", |h| {
        let now = h.query_by_label("Find in diff").map(|node| node.rect());
        still.set(if now.is_some() && now == last.get() { still.get() + 1 } else { 0 });
        last.set(now);
        still.get() >= 3
    });
}

#[test]
fn the_change_buttons_stay_while_a_refresh_reloads_the_diff() {
    let repo = repository();
    let path = repo.path();
    let original: String = (1..=30).map(|n| format!("line {n}\n")).collect();
    commit_file(path, "long.txt", original.as_bytes(), "Add a long file");
    std::fs::write(path.join("long.txt"), original.replace("line 3\n", "three\n")).unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("long.txt").click();
    wait_for_stageable_lines(&mut harness);

    // A refresh, as the periodic or a watched one does, reloads the change's diff and review.
    // The lines stay stageable on every frame of that reload, so their buttons never vanish.
    // The reload is seen by its new diff generation rather than by catching `diff_loading`, which
    // can start and end within one frame when the worker is quick.
    let before = harness.state().repo().expect("repository").diff_generation;
    harness.state_mut().load(false);
    let start = Instant::now();
    loop {
        harness.step();
        let repo = harness.state_mut().repo_mut().expect("repository");
        if repo.diff_generation != before {
            assert!(repo.diff_options.selectable, "the lines stay stageable while the refresh reloads them");
            if !repo.diff_loading {
                break;
            }
        }
        assert!(start.elapsed() < test_timeout(), "timed out waiting for the refresh to reload the diff");
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_for_stageable_lines(&mut harness);
    hover_change_until(&mut harness, "Stage this change");
}

#[test]
fn the_open_diff_steps_through_the_other_changed_files() {
    let repo = repository();
    let path = repo.path();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(path.join(name), format!("{name}\n")).unwrap();
    }
    git(path, &["add", "c.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);
    let open_file = |h: &App| match &h.state().repo().unwrap().selection {
        crate::app::Selection::Change { entry, staged } => Some((entry.path.clone(), *staged)),
        _ => None,
    };
    harness.get_by_label("a.txt").click();
    wait(&mut harness, "a.txt", |h| open_file(h) == Some(("a.txt".into(), false)));
    // Unstaged files come first, in the Changes panel's order, then staged ones.
    let unstaged: Vec<String> = {
        let mut names: Vec<String> =
            harness.state().snapshot().unwrap().status.iter().filter(|e| e.is_unstaged()).map(|e| e.path.clone()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    };
    let count = unstaged.len() + 1;
    let first = unstaged.iter().position(|n| n == "a.txt").unwrap();
    assert!(harness.query_by_label(&format!("{} of {count}", first + 1)).is_some());

    harness.get_by_label_contains("Next file").click();
    wait(&mut harness, "the next file", |h| open_file(h) == Some((unstaged[first + 1].clone(), false)));
    // Option (Alt) with Down goes on to the last unstaged file, then to the staged one.
    for expected in unstaged.iter().skip(first + 2).map(|n| (n.clone(), false)).chain([("c.txt".to_string(), true)]) {
        harness.key_press_modifiers(Modifiers::ALT, Key::ArrowDown);
        wait(&mut harness, "the next file", |h| open_file(h) == Some(expected.clone()));
    }
    assert!(harness.get_by_label_contains("Next file").accesskit_node().is_disabled(), "the last file has no next");
    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    wait(&mut harness, "the previous file", |h| open_file(h) == Some((unstaged.last().unwrap().clone(), false)));
}

/// Turns background fetching on and makes it due now.
fn fetch_in_the_background_now(harness: &mut App) {
    let app = harness.state_mut();
    app.settings.auto_fetch_minutes = 5;
    let active = app.active;
    app.repos[active].next_fetch = std::time::Instant::now();
}

#[test]
fn the_repository_is_fetched_in_the_background_and_the_counts_update_quietly() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"from the other clone\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    assert_eq!(harness.state().snapshot().unwrap().behind, Some(0), "not fetched yet");
    harness.state_mut().notify("A message the person is reading", false);

    fetch_in_the_background_now(&mut harness);
    wait(&mut harness, "the background fetch", |h| h.state().snapshot().is_some_and(|s| s.behind == Some(1)) && h.state().busy.is_none());
    let state = harness.state();
    assert!(state.repo().unwrap().last_fetched.is_some());
    assert_eq!(
        state.notice.as_ref().map(|n| n.text.as_str()),
        Some("A message the person is reading"),
        "a quiet fetch leaves messages alone"
    );
    assert!(state.repo().unwrap().next_fetch > std::time::Instant::now() + std::time::Duration::from_secs(240), "the next is minutes away");
    harness.state_mut().notice = None;
    settle(&mut harness);
    assert!(harness.query_by_label("Fetched just now").is_some());
}

#[test]
fn a_failed_background_fetch_shows_quietly_in_the_status_bar() {
    let repo = repository();
    let path = repo.path();
    let missing = temp_dir();
    git(path, &["remote", "add", "origin", &missing.path().join("gone.git").to_string_lossy()]);
    let mut harness = open(path);
    loaded(&mut harness);

    fetch_in_the_background_now(&mut harness);
    wait(&mut harness, "the background fetch to fail", |h| {
        h.state().repo().is_some_and(|r| r.fetch_problem.is_some()) && h.state().busy.is_none()
    });
    assert!(harness.state().notice.is_none(), "no error message pops up");
    settle(&mut harness);
    assert!(harness.query_all_by_label_contains("Couldn't fetch").next().is_some());

    // Turned off, it does not run again.
    let app = harness.state_mut();
    app.settings.auto_fetch_minutes = 0;
    let active = app.active;
    app.repos[active].next_fetch = std::time::Instant::now();
    app.repos[active].fetch_problem = None;
    harness.run_steps(5);
    assert!(harness.state().busy.is_none() && harness.state().repo().unwrap().fetch_problem.is_none());
}

#[test]
fn the_keyboard_shortcuts_open_from_the_keyboard_the_palette_and_settings() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let shown = |h: &App| h.query_all_by_label_contains("previous or next changed file").next().is_some();

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Slash);
    wait(&mut harness, "the shortcuts from the keyboard", shown);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Slash);
    wait(&mut harness, "the shortcuts to close", |h| !shown(h));

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("keyboard shortcuts".into()));
    harness.step();
    harness.key_press(Key::Enter);
    wait(&mut harness, "the shortcuts from the palette", shown);
    harness.state_mut().show_shortcuts = false;
    settle(&mut harness);

    harness.state_mut().show_settings = true;
    wait(&mut harness, "settings", |h| h.query_by_label("Keyboard shortcuts").is_some());
    harness.get_by_label("Keyboard shortcuts").click();
    wait(&mut harness, "the shortcuts from settings", shown);
}

/// A file or folder dropped onto the window, as the windowing system reports it.
#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

#[test]
fn a_folder_dropped_on_the_window_opens_as_a_repository() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);

    harness.input_mut().dropped_files.push(std::sync::Arc::new(Dropped(second.path().to_path_buf())));
    wait(&mut harness, "the dropped repository", |h| h.state().repos.len() == 2 && h.state().snapshot().is_some());
    let active = harness.state().repo().unwrap().path.clone();
    assert_eq!(active.canonicalize().unwrap(), second.path().canonicalize().unwrap(), "the dropped folder is the active tab");

    // A file is not a repository: dropping one says so and opens nothing.
    harness.input_mut().dropped_files.push(std::sync::Arc::new(Dropped(second.path().join("notes.txt"))));
    wait(&mut harness, "the hint", |h| h.state().notice.as_ref().is_some_and(|n| n.text.contains("Drop a folder")));
    assert_eq!(harness.state().repos.len(), 2);
}

#[test]
fn changed_files_show_how_many_lines_they_add_and_remove() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nSECOND\nthird\n").unwrap();
    std::fs::write(path.join("new.txt"), "a\nb\nc\nd\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the counts", |h| h.query_by_label("+4").is_some());
    // notes.txt replaces one line and adds one; new.txt adds four.
    assert!(harness.query_by_label("+2").is_some() && harness.query_by_label("−1").is_some());
}

#[test]
fn a_long_list_of_changes_can_be_filtered_by_path() {
    let repo = repository();
    let path = repo.path();
    std::fs::create_dir_all(path.join("docs")).unwrap();
    for n in 0..12 {
        std::fs::write(path.join(format!("file{n:02}.txt")), "x\n").unwrap();
    }
    std::fs::write(path.join("docs/guide.md"), "# Guide\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    assert!(harness.query_by_label("Filter changed files").is_some(), "many changes offer a filter");

    harness.get_by_label("Filter changed files").click();
    harness.step();
    harness.event(egui::Event::Text("GUIDE".into()));
    wait(&mut harness, "the filtered list", |h| h.query_by_label_contains("Unstaged files (1 of 13)").is_some());
    assert!(harness.query_by_label("guide.md").is_some() || harness.query_by_label("docs/guide.md").is_some());
    assert!(harness.query_by_label("file00.txt").is_none(), "other files are hidden");
}

#[test]
fn a_changed_file_opens_in_its_default_app_from_its_menu() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    crate::ui::changes::OPENED.with(|opened| opened.borrow_mut().clear());
    harness.get_by_label("notes.txt").click_secondary();
    wait(&mut harness, "the file's menu", |h| h.query_all_by_label_contains("Open in default app").next().is_some());
    harness.get_by_label_contains("Open in default app").click();
    settle(&mut harness);
    let opened = crate::ui::changes::OPENED.with(|opened| opened.borrow().clone());
    let canonical = |p: &Path| p.canonicalize().unwrap();
    assert_eq!(opened.iter().map(|p| canonical(p)).collect::<Vec<_>>(), vec![canonical(&path.join("notes.txt"))]);
}

#[test]
fn commit_and_push_sends_the_new_commit_from_the_commit_box_or_the_keyboard() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    std::fs::write(path.join("notes.txt"), "pushed\n").unwrap();
    git(path, &["add", "notes.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);
    let remote_head = || git(remote.path(), &["rev-parse", "refs/heads/main"]);

    type_into(&mut harness, "Commit summary", "Push from the commit box");
    harness.get_by_label_contains("Commit and push").click();
    idle(&mut harness);
    wait(&mut harness, "the push", |_| remote_head() == git(path, &["rev-parse", "HEAD"]));
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Push from the commit box");
    assert!(harness.state().repo().unwrap().draft.is_empty(), "the message is cleared");

    std::fs::write(path.join("notes.txt"), "pushed again\n").unwrap();
    git(path, &["add", "notes.txt"]);
    harness.state_mut().load(true);
    idle(&mut harness);
    wait(&mut harness, "the staged change", |h| h.state().snapshot().is_some_and(|s| s.staged_count() == 1));
    type_into(&mut harness, "Commit summary", "Push from the keyboard");
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter);
    idle(&mut harness);
    wait(&mut harness, "the second push", |_| remote_head() == git(path, &["rev-parse", "HEAD"]));
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Push from the keyboard");
    assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "4", "one commit each time, not two");
}

#[test]
fn a_changed_image_shows_both_versions_in_the_diff() {
    let repo = repository();
    let path = repo.path();
    let image = |width, height| {
        image::RgbaImage::from_pixel(width, height, image::Rgba([40, 120, 200, 255])).save(path.join("icon.png")).unwrap();
    };
    image(4, 3);
    git(path, &["add", "icon.png"]);
    git(path, &["commit", "-q", "-m", "Add the icon"]);
    image(8, 6);
    let mut harness = open(path);
    loaded(&mut harness);

    // Unstaged: the index's version against the working file.
    harness.get_by_label("icon.png").click();
    wait(&mut harness, "both versions", |h| shows(h, "4 × 3") && shows(h, "8 × 6"));

    // Staged: HEAD's version against the index.
    image(2, 2);
    git(path, &["add", "icon.png"]);
    harness.state_mut().load(true);
    idle(&mut harness);
    let staged = harness.state().snapshot().unwrap().status.iter().find(|e| e.path == "icon.png").cloned().unwrap();
    harness.state_mut().select_change(staged, true);
    wait(&mut harness, "the staged versions", |h| shows(h, "4 × 3") && shows(h, "2 × 2") && !shows(h, "8 × 6"));

    // A commit's image: its parent's version (none, for an added file) against the commit's.
    let added = git(path, &["rev-parse", "HEAD"]);
    harness.state_mut().select_commit_file(added, Some("icon.png".into()));
    wait(&mut harness, "the committed image", |h| shows(h, "4 × 3") && shows(h, "Added in this change"));
}

#[test]
fn command_and_a_number_switches_repository_tabs() {
    let first = repository();
    let second = repository();
    let third = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    for repo in [&second, &third] {
        harness.state_mut().open(repo.path().to_path_buf());
        wait(&mut harness, "the tab", |h| h.state().snapshot().is_some() && !h.state().repo().unwrap().loading);
    }
    assert_eq!(harness.state().active, 2);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num1);
    wait(&mut harness, "the first tab", |h| h.state().active == 0);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    wait(&mut harness, "the second tab", |h| h.state().active == 1);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num9);
    wait(&mut harness, "the last tab", |h| h.state().active == 2);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num5);
    harness.run_steps(3);
    assert_eq!(harness.state().active, 2, "a tab that does not exist changes nothing");
}

#[test]
fn a_pull_request_opens_on_github_for_the_current_branch() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/acme/app.git"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(path, &["branch", "--set-upstream-to=origin/main", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow_mut().clear());

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    wait(&mut harness, "the palette", |h| h.state().palette.is_some());
    harness.event(egui::Event::Text("create pull request".into()));
    harness.step();
    harness.key_press(Key::Enter);
    // The command opens the Create pull request dialog; its browser button is the fallback.
    wait(&mut harness, "the pull request dialog", |h| h.state().pull_request.is_some());
    // The base lookup can add a message above the buttons, so wait for it and a still button.
    wait(&mut harness, "the base lookup", |h| h.state().pull_request.as_ref().is_some_and(|d| d.settled()));
    let last = std::cell::Cell::new(None);
    wait(&mut harness, "the buttons to settle", |h| {
        let rect = h.get_by_label_contains("Open in browser instead").rect();
        last.replace(Some(rect)) == Some(rect)
    });
    harness.get_by_label_contains("Open in browser instead").click();
    settle(&mut harness);
    let opened = crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow().clone());
    assert_eq!(opened, vec!["https://github.com/acme/app/compare/main?expand=1".to_string()]);
}

/// Selects the shown diff's line with this text, as clicking it would.
fn select_line(harness: &mut App, text: &str) {
    let app = harness.state_mut();
    let active = app.active;
    let repo = &mut app.repos[active];
    let index = repo.diff.as_ref().unwrap().lines.iter().position(|line| line.text == text).expect("the line is shown");
    repo.diff_options.selected.insert(index);
}

#[test]
fn lines_of_a_new_file_can_be_staged_on_their_own() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("new.txt"), "one\ntwo\nthree\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("new.txt").click();
    wait(&mut harness, "stageable lines", |h| h.state().repo().is_some_and(|r| r.diff_options.selectable));

    select_line(&mut harness, "+two");
    wait(&mut harness, "the selection bar", |h| h.query_all_by_label_contains("Stage selected lines").next().is_some());
    harness.get_by_label_contains("Stage selected lines").click();
    idle(&mut harness);
    wait(&mut harness, "the staged line", |_| git(path, &["show", ":new.txt"]) == "two");
    assert_eq!(std::fs::read_to_string(path.join("new.txt")).unwrap(), "one\ntwo\nthree\n", "the file keeps every line");
}

#[test]
fn selected_lines_can_be_discarded_and_the_discard_undone() {
    let repo = repository();
    let path = repo.path();
    let edited = "first\nsecond\nthird\nfourth\n";
    std::fs::write(path.join("notes.txt"), edited).unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "stageable lines", |h| h.state().repo().is_some_and(|r| r.diff_options.selectable));

    select_line(&mut harness, "+third");
    wait(&mut harness, "the selection bar", |h| h.query_all_by_label_contains("Discard selected lines").next().is_some());
    harness.get_by_label_contains("Discard selected lines").click();
    wait(&mut harness, "the confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Discard").last().expect("the confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "the line discarded", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap() == "first\nsecond\nfourth\n");
    wait(&mut harness, "Undo discard", |h| h.query_all_by_label_contains("Undo discard").next().is_some());
    harness.get_by_label_contains("Undo discard").click();
    idle(&mut harness);
    wait(&mut harness, "the line restored", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap() == edited);
}

#[test]
fn the_interface_size_changes_from_settings_or_the_keyboard_and_is_remembered() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.state_mut().show_settings = true;
    settle(&mut harness);
    // The interface size is at the end of Settings, which scrolls in a window of this height.
    harness.run_steps(4);
    let over = harness.get_by_role_and_label(Role::Label, "Appearance").rect().center();
    for _ in 0..10 {
        harness.hover_at(over);
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    settle(&mut harness);
    wait(&mut harness, "settings", |h| h.query_by_label("100%").is_some());
    harness.get_by_label("+").click();
    wait(&mut harness, "a larger interface", |h| {
        (h.ctx.zoom_factor() - 1.1).abs() < 0.001 && (h.state().settings.zoom - 1.1).abs() < 0.001
    });
    assert!(harness.query_by_label("110%").is_some());

    harness.state_mut().show_settings = false;
    settle(&mut harness);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num0);
    wait(&mut harness, "normal size", |h| (h.state().settings.zoom - 1.0).abs() < 0.001);

    // A size saved earlier is applied when NiceGit starts.
    harness.state_mut().settings.zoom = 1.3;
    harness.state_mut().zoom_applied = false;
    wait(&mut harness, "the saved size", |h| (h.ctx.zoom_factor() - 1.3).abs() < 0.001);
}

#[test]
fn the_plus_beside_a_line_stages_it_and_the_minus_unstages_it() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nsecond\nthird\nfourth\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the line buttons", |h| h.query_by_label("Stage line 4").is_some());

    // + stages the one line beside it.
    harness.get_by_label("Stage line 4").click();
    idle(&mut harness);
    wait(&mut harness, "the staged line", |_| git(path, &["show", ":notes.txt"]) == "first\nsecond\nfourth");
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\nthird\nfourth\n");

    // In the staged diff, − unstages it again.
    let staged = harness.state().snapshot().unwrap().status.iter().find(|e| e.path == "notes.txt").cloned().unwrap();
    harness.state_mut().select_change(staged, true);
    wait(&mut harness, "the staged line's button", |h| h.query_by_label("Unstage line 3").is_some());
    harness.get_by_label("Unstage line 3").click();
    idle(&mut harness);
    wait(&mut harness, "nothing staged", |_| git(path, &["diff", "--cached", "--name-only"]).is_empty());
}

#[test]
fn local_branches_show_how_far_they_are_from_their_upstreams() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    // feature is pushed, then gets a commit of its own; old is pushed, then deleted remotely.
    git(path, &["push", "-q", "-u", "origin", "feature"]);
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "feature.txt", b"work\n", "Feature work");
    git(path, &["switch", "-q", "main"]);
    git(path, &["branch", "old", "main"]);
    git(path, &["push", "-q", "-u", "origin", "old"]);
    git(remote.path(), &["branch", "-D", "old"]);
    git(path, &["fetch", "-q", "--prune"]);
    let mut harness = open(path);
    loaded(&mut harness);

    wait(&mut harness, "the tracking", |h| shows(h, "↑1 ↓0") && shows(h, "gone"));
}

#[test]
fn a_recent_commit_summary_can_be_reused() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.get_by_label("Recent commit summaries").click();
    wait(&mut harness, "the recent summaries", |h| h.query_by_label("Use a recent summary").is_some());
    // History rows share the button role, so the menu's entry is the match nearest the button that opened it.
    let trigger = harness.get_by_role_and_label(Role::Button, "Recent commit summaries").rect().center();
    let entry = harness
        .get_all_by_role_and_label(Role::Button, "Start the notes")
        .min_by(|a, b| a.rect().center().distance(trigger).total_cmp(&b.rect().center().distance(trigger)))
        .expect("the menu entry");
    entry.click();
    settle(&mut harness);
    assert_eq!(harness.state().repo().unwrap().draft.summary, "Start the notes");
}

#[test]
fn the_fetch_button_counts_commits_waiting_to_be_pulled() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"theirs\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    git(path, &["fetch", "-q"]);
    let mut harness = open(path);
    loaded(&mut harness);
    assert_eq!(harness.state().snapshot().unwrap().behind, Some(1));

    harness.get_by_label("Fetch").hover();
    wait(&mut harness, "the count in the tooltip", |h| shows(h, "1 commit to pull"));
}

#[test]
fn the_open_diff_can_be_copied() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| h.query_by_label("Copy this diff").is_some());
    harness.get_by_label("Copy this diff").click();
    let mut copied = None;
    for _ in 0..5 {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
        if copied.is_some() {
            break;
        }
    }
    let copied = copied.expect("the diff was copied");
    assert!(copied.starts_with("diff --git a/notes.txt b/notes.txt\n"), "{copied}");
    assert!(copied.contains("\n-second\n+changed\n"), "{copied}");
    // What was copied applies as a patch, as Git printed it.
    git(path, &["checkout", "--", "notes.txt"]);
    std::fs::write(path.join("copied.patch"), &copied).unwrap();
    git(path, &["apply", "copied.patch"]);
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nchanged\n");
}

/// Opens a commit's menu from the graph, with its Copy submenu open.
fn open_copy_menu(harness: &mut App, subject: &str) {
    // The subject is also the inspector's heading once the commit is selected, so the graph row is asked for by role.
    harness.get_by_role_and_label(Role::Button, subject).click_secondary();
    settle(harness);
    harness.get_by_label_contains(&format!("{}  Copy", icon::COPY)).click();
    settle(harness);
}

/// The text copied in the frame the interface last ran.
fn copied_in_last_frame(harness: &mut App) -> Vec<String> {
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// A commit whose message has a body, made on top of the checkout.
fn commit_with_body(path: &Path) -> &'static str {
    git(path, &["commit", "-q", "--allow-empty", "-m", "Explain the change", "-m", "Body line one\nBody line two"]);
    "Explain the change\n\nBody line one\nBody line two"
}

#[test]
fn copy_the_short_id_and_author_from_the_commit_menu() {
    let repo = repository();
    let path = repo.path();
    let short = git(path, &["rev-parse", "--short", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);

    open_copy_menu(&mut harness, "Add a second line");
    harness.get_by_role_and_label(Role::Button, "Short commit ID").click();
    harness.step();
    assert_eq!(copied_in_last_frame(&mut harness), vec![short], "the short ID is what the graph shows");

    open_copy_menu(&mut harness, "Add a second line");
    harness.get_by_role_and_label(Role::Button, "Author").click();
    harness.step();
    assert_eq!(copied_in_last_frame(&mut harness), vec!["Test <test@example.invalid>".to_string()]);
}

#[test]
fn copy_a_commits_message_read_in_the_background() {
    let repo = repository();
    let path = repo.path();
    let message = commit_with_body(path);
    let mut harness = open(path);
    loaded(&mut harness);

    // The commit is not selected, so its message is read in the background and copied when it arrives.
    open_copy_menu(&mut harness, "Explain the change");
    harness.get_by_role_and_label(Role::Button, "Message").click();
    let start = Instant::now();
    let mut copied = Vec::new();
    while copied.is_empty() {
        harness.step();
        copied = copied_in_last_frame(&mut harness);
        assert!(start.elapsed() < test_timeout(), "the message was never copied");
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(copied, vec![message.to_string()]);
    assert_eq!(harness.state().notice.as_ref().map(|n| n.text.as_str()), Some("Copied the commit message."));
    assert!(harness.state().repo().is_some_and(|r| r.message_copy.is_none()), "the read is finished");
}

#[test]
fn copy_a_selected_commits_message_at_once() {
    let repo = repository();
    let path = repo.path();
    let message = commit_with_body(path);
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Explain the change").click();
    wait(&mut harness, "the commit's details", |h| {
        h.state().repo().is_some_and(|r| r.details.as_ref().is_some_and(|task| task.peek().is_some()))
    });
    settle(&mut harness);

    // Its details are already in the inspector, so the message is copied in the next frame.
    open_copy_menu(&mut harness, "Explain the change");
    harness.get_by_role_and_label(Role::Button, "Message").click();
    harness.step();
    assert_eq!(copied_in_last_frame(&mut harness), vec![message.to_string()]);
    assert!(harness.state().repo().is_some_and(|r| r.message_copy.is_none()), "nothing was read in the background");
}

#[test]
fn copy_the_message_from_the_inspector_menu() {
    let repo = repository();
    let path = repo.path();
    let message = commit_with_body(path);
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Explain the change").click();
    wait(&mut harness, "the commit's details", |h| {
        h.state().repo().is_some_and(|r| r.details.as_ref().is_some_and(|task| task.peek().is_some()))
    });
    settle(&mut harness);

    harness.get_by_label("More actions for this commit").click();
    settle(&mut harness);
    harness.get_by_label_contains(&format!("{}  Copy", icon::COPY)).click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, "Message").click();
    harness.step();
    assert_eq!(copied_in_last_frame(&mut harness), vec![message.to_string()]);
}

#[test]
fn a_commits_files_show_how_many_lines_they_change() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.get_by_label("Add a second line").click();
    wait(&mut harness, "the commit's files", |h| h.state().repo().is_some_and(|r| !r.commit_files.is_empty()));
    // The commit adds the line "second" to notes.txt.
    wait(&mut harness, "the count", |h| h.query_by_label("+1").is_some());
    harness.get_by_label("+1").hover();
    wait(&mut harness, "the exact count", |h| shows(h, "1 line added, 0 lines removed"));
}

#[test]
fn repository_tabs_count_their_uncommitted_changes() {
    let first = repository();
    let second = repository();
    for n in 0..7 {
        std::fs::write(second.path().join(format!("new{n}.txt")), "x\n").unwrap();
    }
    let mut harness = open(first.path());
    loaded(&mut harness);
    harness.state_mut().open(second.path().to_path_buf());
    wait(&mut harness, "the second tab", |h| h.state().repos.len() == 2 && h.state().snapshot().is_some());
    // The first tab is clean, so only the second shows a count.
    let count = format!("{} 7", icon::PENCIL_SIMPLE);
    wait(&mut harness, "the count", |h| h.query_by_label(&count).is_some());
    harness.get_by_label(&count).hover();
    wait(&mut harness, "the tooltip", |h| shows(h, "7 uncommitted changes"));
}

#[test]
fn changed_files_open_in_the_external_editor_from_settings() {
    assert_eq!(crate::ui::changes::editor_name("code --reuse-window"), "VS Code");
    assert_eq!(crate::ui::changes::editor_name("/usr/local/bin/zed"), "Zed");
    assert_eq!(crate::ui::changes::editor_name("nvim-qt"), "nvim-qt");

    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    crate::ui::changes::EDITED.with(|edited| edited.borrow_mut().clear());
    let edited = || crate::ui::changes::EDITED.with(|edited| edited.borrow().clone());
    let canonical = |p: &Path| p.canonicalize().unwrap();

    // With no editor set, the menu does not offer one.
    harness.get_by_label("notes.txt").click_secondary();
    wait(&mut harness, "the file's menu", |h| shows(h, "Open in default app"));
    assert!(!shows(&harness, "Open in VS Code"));
    harness.key_press(Key::Escape);
    settle(&mut harness);

    harness.state_mut().settings.external_editor = "code --reuse-window".into();
    harness.get_by_label("notes.txt").click_secondary();
    wait(&mut harness, "the editor in the menu", |h| shows(h, "Open in VS Code"));
    harness.get_by_label_contains("Open in VS Code").click();
    settle(&mut harness);
    let opened = edited();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].0, "code --reuse-window");
    assert_eq!(canonical(&opened[0].1), canonical(&path.join("notes.txt")));

    // The open diff offers it too.
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff's editor button", |h| h.query_by_label("Open in VS Code").is_some());
    harness.get_by_label("Open in VS Code").click();
    settle(&mut harness);
    assert_eq!(edited().len(), 2);
}

#[test]
fn the_open_file_stages_and_unstages_from_the_diff_and_stays_open() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    let open_side = |h: &App| match &h.state().repo().unwrap().selection {
        crate::app::Selection::Change { entry, staged } if entry.path == "notes.txt" => Some(*staged),
        _ => None,
    };
    // The exact labels: the commit button can read "Stage files to commit".
    let stage = format!("{}  Stage file", icon::PLUS_CIRCLE);
    let unstage = format!("{}  Unstage file", icon::MINUS_CIRCLE);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| h.query_by_label(&stage).is_some());

    harness.get_by_label(&stage).click();
    idle(&mut harness);
    wait(&mut harness, "the staged side", |h| open_side(h) == Some(true) && h.query_by_label(&unstage).is_some());
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "notes.txt");

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    idle(&mut harness);
    wait(&mut harness, "the unstaged side", |h| open_side(h) == Some(false));
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn every_change_can_be_staged_and_committed_at_once() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    std::fs::write(path.join("new.txt"), "new\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    assert!(!shows(&harness, "Stage all 2 and commit"), "offered only once a summary is written");

    type_into(&mut harness, "Commit summary", "Everything at once");
    wait(&mut harness, "the button", |h| shows(h, "Stage all 2 and commit"));
    harness.get_by_label_contains("Stage all 2 and commit").click();
    idle(&mut harness);
    wait(&mut harness, "the commit", |_| git(path, &["log", "-1", "--format=%s"]) == "Everything at once");
    assert_eq!(git(path, &["status", "--porcelain"]), "", "every change went into the commit");
    assert_eq!(git(path, &["show", "--name-only", "--format="]), "new.txt\nnotes.txt");
}

#[test]
fn a_large_changed_file_is_pointed_out_and_the_open_file_can_be_discarded() {
    let repo = repository();
    let path = repo.path();
    // A sparse file: large on paper, quick to make.
    std::fs::File::create(path.join("video.mov")).unwrap().set_len(51_000_000).unwrap();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    let tag = format!("{} 51 MB", icon::WARNING);
    wait(&mut harness, "the size warning", |h| h.query_by_label(&tag).is_some());

    // The open file's diff can discard it, after confirming.
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff", |h| h.query_by_label("Discard this file's changes…").is_some());
    harness.get_by_label("Discard this file's changes…").click();
    wait(&mut harness, "the confirmation", |h| h.state().dialog.is_some());
    harness.get_all_by_label("Discard").last().expect("the confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "the discard", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap() == "first\nsecond\n");
}

#[test]
fn a_refused_push_explains_why_and_offers_to_merge_or_rebase() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "theirs.txt", b"theirs\n", "Work from elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    commit_file(path, "mine.txt", b"mine\n", "Work from here");
    let mut harness = open(path);
    loaded(&mut harness);

    // The button counts the commits to push, as "Push 1".
    let push_label = |h: &App| match h.state().snapshot().and_then(|s| s.ahead) {
        Some(ahead) if ahead > 0 => format!("Push {ahead}"),
        _ => "Push".to_string(),
    };
    let label = push_label(&harness);
    toolbar_button(&mut harness, &label);
    idle(&mut harness);
    wait(&mut harness, "the explanation", |h| {
        shows(h, "the remote has commits this branch does not") && h.query_by_label("Merge or rebase…").is_some()
    });
    harness.get_by_label("Merge or rebase…").click();
    idle(&mut harness);
    // After fetching, the usual merge or rebase choice opens for the upstream.
    wait(&mut harness, "the merge or rebase choice", |h| shows(h, "Integrate origin/main"));
    harness.get_by_label(&format!("{}  Merge…", icon::GIT_MERGE)).click();
    wait(&mut harness, "the merge confirmation", |h| shows(h, "Merge origin/main into main?"));
    harness.get_by_role_and_label(Role::Button, "Merge").click();
    idle(&mut harness);
    wait(&mut harness, "their commit merged in", |_| path.join("theirs.txt").exists());

    let label = push_label(&harness);
    toolbar_button(&mut harness, &label);
    idle(&mut harness);
    wait(&mut harness, "the push", |_| git(remote.path(), &["rev-parse", "main"]) == git(path, &["rev-parse", "HEAD"]));
}

#[test]
fn a_commit_without_an_identity_explains_and_opens_its_settings() {
    let repo = repository();
    let path = repo.path();
    // An empty name in the repository's own config, as Git refuses for someone not yet set up.
    git(path, &["config", "user.name", ""]);
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    git(path, &["add", "notes.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);

    type_into(&mut harness, "Commit summary", "Without a name");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    idle(&mut harness);
    wait(&mut harness, "the explanation", |h| {
        shows(h, "Git needs your name and email") && h.query_by_label("Set your identity…").is_some()
    });
    harness.get_by_label("Set your identity…").click();
    wait(&mut harness, "repository settings", |h| h.state().tools.iter().any(|tool| tool.title().contains("Settings")));
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Add a second line", "nothing was committed");
    assert_eq!(harness.state().repo().unwrap().draft.summary, "Without a name", "the message is given back");
}

#[test]
fn an_unreachable_remote_is_explained_in_plain_words() {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://nicegit-test.invalid/app.git"]);
    let mut harness = open(path);
    loaded(&mut harness);
    toolbar_button(&mut harness, "Fetch");
    idle(&mut harness);
    wait(&mut harness, "the explanation", |h| {
        h.state().notice.as_ref().is_some_and(|n| {
            n.text.contains("could not be reached") && n.detail.as_deref().is_some_and(|d| d.contains("nicegit-test.invalid"))
        })
    });
}

#[test]
fn committing_away_from_a_branch_warns_and_offers_a_branch_first() {
    let repo = repository();
    let path = repo.path();
    git(path, &["checkout", "-q", "--detach", "HEAD"]);
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the warning", |h| shows(h, "You are not on a branch"));

    harness.get_by_label_contains("Create branch here…").click();
    wait(&mut harness, "the new branch dialog", |h| h.state().dialog.is_some());
    harness.event(egui::Event::Text("rescued-work".into()));
    harness.step();
    harness.get_by_label("OK").click();
    idle(&mut harness);
    wait(&mut harness, "the new branch", |_| git(path, &["branch", "--show-current"]) == "rescued-work");
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nchanged\n", "the change is kept");
    wait(&mut harness, "the warning gone", |h| !shows(h, "You are not on a branch"));
}

#[test]
fn a_pull_blocked_by_uncommitted_changes_offers_to_stash_them() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    commit_file(&clone, "notes.txt", b"first\nsecond\nfrom elsewhere\n", "Edit the notes elsewhere");
    git(&clone, &["push", "-q", "origin", "main"]);
    std::fs::write(path.join("notes.txt"), "first\nsecond\nmine\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.state_mut().pull();
    idle(&mut harness);
    wait(&mut harness, "the explanation", |h| {
        shows(h, "would overwrite uncommitted changes") && h.query_by_label("Stash changes…").is_some()
    });
    harness.get_by_label("Stash changes…").click();
    wait(&mut harness, "the stash dialog", |h| h.state().dialog.is_some());
    // The message is optional, so OK works with the field left empty.
    harness.get_by_label("OK").click();
    idle(&mut harness);
    wait(&mut harness, "the stash", |_| !git(path, &["stash", "list"]).is_empty());

    harness.state_mut().pull();
    idle(&mut harness);
    wait(&mut harness, "the pull", |_| std::fs::read_to_string(path.join("notes.txt")).unwrap().contains("from elsewhere"));
}

#[test]
fn a_merge_that_stops_at_conflicts_says_what_to_do_next() {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    std::fs::write(path.join("notes.txt"), "first\nfrom feature\n").unwrap();
    git(path, &["commit", "-qam", "Change notes on feature"]);
    git(path, &["switch", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("feature").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(&mut harness, "the merge confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Merge").click();
    idle(&mut harness);
    let notice = harness.state().notice.as_ref().map(|n| (n.text.clone(), n.detail.clone())).expect("a message");
    assert_eq!(
        notice.0,
        "The merge stopped at conflicts in 1 file. Resolve them from the banner above the history, then continue, or abort to go back."
    );
    assert!(notice.1.is_some_and(|detail| detail.contains("git merge")), "Git's words stay in the tooltip");
}

#[test]
fn a_branch_name_git_refuses_is_explained() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let create = |harness: &mut App, name: &str| {
        toolbar_button(harness, "Branch");
        wait(harness, "the new branch dialog", |h| h.state().dialog.is_some());
        harness.event(egui::Event::Text(name.into()));
        harness.step();
        harness.get_by_label("OK").click();
        idle(harness);
    };
    // A name Git would refuse is explained while it is typed, and OK waits for a valid one.
    toolbar_button(&mut harness, "Branch");
    wait(&mut harness, "the new branch dialog", |h| h.state().dialog.is_some());
    harness.event(egui::Event::Text("my new..branch".into()));
    wait(&mut harness, "the hint", |h| shows(h, "Names cannot contain spaces."));
    assert!(harness.get_by_label("OK").accesskit_node().is_disabled());
    harness.key_press(Key::Escape);
    harness.state_mut().dialog = None;
    settle(&mut harness);
    // A name that is taken is only known to Git, which refuses it; that is explained afterwards.
    create(&mut harness, "feature");
    wait(&mut harness, "the explanation", |h| {
        h.state().notice.as_ref().is_some_and(|n| n.text.contains("A branch with that name already exists"))
    });
    assert_eq!(git(repo.path(), &["branch", "--show-current"]), "main");
}

/// Whether two paths name the same folder, whatever prefix or symbolic link each is written with.
fn same_folder(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap()
}

#[test]
fn middle_clicking_a_repository_tab_closes_it() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    harness.state_mut().open(second.path().to_path_buf());
    wait(&mut harness, "the second tab", |h| h.state().repos.len() == 2 && h.state().snapshot().is_some());
    let name = folder_name(first.path());
    let rect = harness.get_all_by_label(&name).next().unwrap().rect();
    harness.hover_at(rect.center());
    harness.step();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: rect.center(),
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    wait(&mut harness, "the first tab to close", |h| h.state().repos.len() == 1);
    assert!(same_folder(&harness.state().repos[0].path, second.path()), "the second repository remains");
}

#[test]
fn command_w_closes_the_open_window_first_then_the_repository_tab() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    harness.state_mut().open(second.path().to_path_buf());
    wait(&mut harness, "the second tab", |h| h.state().repos.len() == 2 && h.state().snapshot().is_some());
    harness.state_mut().open_tool(Box::new(crate::tools::commit_search::CommitSearchWindow::new()));
    wait(&mut harness, "the search window", |h| !h.state().tools.is_empty());

    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    wait(&mut harness, "the window to close", |h| h.state().tools.is_empty());
    assert_eq!(harness.state().repos.len(), 2, "the window closes before the tab");

    harness.key_press_modifiers(Modifiers::COMMAND, Key::W);
    wait(&mut harness, "the repository tab to close", |h| h.state().repos.len() == 1);
    assert!(same_folder(&harness.state().repos[0].path, first.path()), "the first repository remains");
}

#[test]
fn a_repository_tabs_menu_closes_others_copies_and_reveals_its_path() {
    let first = repository();
    let second = repository();
    let third = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    for repo in [&second, &third] {
        harness.state_mut().open(repo.path().to_path_buf());
        wait(&mut harness, "the tab", |h| h.state().snapshot().is_some() && !h.state().repo().unwrap().loading);
    }

    let second_name = folder_name(second.path());
    harness.get_all_by_label(&second_name).next().unwrap().click_secondary();
    wait(&mut harness, "the tab menu", |h| h.query_all_by_label_contains("Close other tabs").next().is_some());
    settle(&mut harness);
    harness.get_by_label_contains("Close other tabs").click();
    wait(&mut harness, "the other tabs to close", |h| h.state().repos.len() == 1);
    assert!(same_folder(&harness.state().repos[0].path, second.path()), "the chosen repository remains");
    assert_eq!(harness.state().active, 0);

    crate::ui::changes::REVEALED.with(|revealed| revealed.borrow_mut().clear());
    harness.get_all_by_label(&second_name).next().unwrap().click_secondary();
    wait(&mut harness, "the tab menu", |h| h.query_all_by_label_contains("Show in file manager").next().is_some());
    settle(&mut harness);
    harness.get_by_label_contains("Show in file manager").click();
    wait(&mut harness, "the file manager", |_| crate::ui::changes::REVEALED.with(|revealed| !revealed.borrow().is_empty()));
    let revealed = crate::ui::changes::REVEALED.with(|revealed| revealed.borrow().clone());
    assert_eq!(revealed.len(), 1, "one folder is shown");
    assert!(same_folder(&revealed[0], second.path()), "the repository's folder is shown");

    harness.get_all_by_label(&second_name).next().unwrap().click_secondary();
    wait(&mut harness, "the tab menu", |h| h.query_all_by_label_contains("Copy path").next().is_some());
    settle(&mut harness);
    harness.get_by_label_contains("Copy path").click();
    let mut copied = None;
    for _ in 0..5 {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
        if copied.is_some() {
            break;
        }
    }
    let copied = copied.expect("the path was copied");
    assert!(same_folder(Path::new(&copied), second.path()), "{copied}");
}

// MARK: Pushing a new tag

/// Opens the New tag dialog from HEAD's graph menu, naming the tag `name`.
fn new_tag_on_head(harness: &mut App, name: &str) {
    harness.get_by_label("Add a second line").click_secondary();
    settle(harness);
    harness.get_by_label_contains("Create tag here").click();
    wait(harness, "the tag dialog", |h| h.query_by_role_and_label(Role::TextInput, "Tag name").is_some());
    type_into(harness, "Tag name", name);
}

#[test]
fn create_tag_and_push_it() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let bare = remote.path();
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    harness.get_by_label("Push to remote").click();
    settle(&mut harness);
    harness.get_by_label("Create and push").click();
    idle(&mut harness);

    wait(&mut harness, "the tag on the remote", |_| git(bare, &["tag", "--list"]).contains("v9.9.9"));
    assert!(git(path, &["tag", "--list"]).contains("v9.9.9"), "the local tag exists");
}

#[test]
fn create_annotated_tag_and_push_it() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let bare = remote.path();
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    harness.get_by_label("Annotated, with a message").click();
    settle(&mut harness);
    type_into(&mut harness, "Tag message", "First release");
    harness.get_by_label("Push to remote").click();
    settle(&mut harness);
    harness.get_by_label("Create and push").click();
    idle(&mut harness);

    wait(&mut harness, "the tag on the remote", |_| git(bare, &["tag", "--list"]).contains("v9.9.9"));
    assert_eq!(git(path, &["cat-file", "-t", "refs/tags/v9.9.9"]), "tag", "the local tag is annotated");
    assert_eq!(
        git(bare, &["rev-parse", "refs/tags/v9.9.9"]),
        git(path, &["rev-parse", "refs/tags/v9.9.9"]),
        "the remote's tag is the same tag object as the local one"
    );
}

#[test]
fn create_tag_without_push_stays_local() {
    let repo = repository();
    let path = repo.path();
    let remote = publish_to_bare(path);
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    harness.get_by_label("OK").click();
    idle(&mut harness);

    assert!(git(path, &["tag", "--list"]).contains("v9.9.9"), "the local tag exists");
    assert!(git(remote.path(), &["tag", "--list"]).is_empty(), "the remote has no tag");
}

#[test]
fn signing_is_offered_only_for_an_annotated_tag() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    // A lightweight tag cannot be signed, so the box is shown unticked and disabled.
    assert!(harness.get_by_role_and_label(Role::CheckBox, "Sign with your signing key").accesskit_node().is_disabled());
    assert_ne!(
        harness.get_by_role_and_label(Role::CheckBox, "Sign with your signing key").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );

    harness.get_by_label("Annotated, with a message").click();
    settle(&mut harness);
    assert!(!harness.get_by_role_and_label(Role::CheckBox, "Sign with your signing key").accesskit_node().is_disabled());
}

#[test]
fn create_signed_annotated_tag_from_the_dialog() {
    let repo = repository();
    let path = repo.path();
    let keys = temp_dir();
    let key = keys.path().join("signing");
    let made = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"]).arg(&key).output();
    let Ok(made) = made else {
        eprintln!("ssh-keygen is not installed; skipping");
        return;
    };
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    // Repository-local settings, so a machine's own signing program is not used.
    let key_path = key.to_string_lossy().replace('\\', "/");
    git(path, &["config", "gpg.format", "ssh"]);
    git(path, &["config", "gpg.ssh.program", "ssh-keygen"]);
    git(path, &["config", "user.signingkey", &key_path]);
    // A machine's global settings can stop Git signing, for example an empty gpg.format, which
    // the repository's own value does not override.
    let probe = Command::new("git").args(["tag", "--sign", "--message", "probe", "nicegit-probe", "HEAD"]).current_dir(path).output();
    if !probe.is_ok_and(|output| output.status.success()) {
        eprintln!("Git cannot sign tags with this machine's settings; skipping");
        return;
    }
    git(path, &["tag", "--delete", "nicegit-probe"]);
    let mut harness = open(path);
    wait(&mut harness, "the signing program trust prompt", |h| shows(h, "gpg.ssh.program"));
    harness.get_by_label("Trust and open").click();
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    harness.get_by_label("Annotated, with a message").click();
    settle(&mut harness);
    harness.get_by_role_and_label(Role::CheckBox, "Sign with your signing key").click();
    settle(&mut harness);
    type_into(&mut harness, "Tag message", "First release");
    harness.get_by_label("OK").click();
    idle(&mut harness);

    assert!(git(path, &["cat-file", "tag", "v9.9.9"]).contains("-----BEGIN SSH SIGNATURE-----"), "the tag is signed");
    assert!(
        harness.state().notice.as_ref().is_some_and(|n| n.text.contains("Created signed tag v9.9.9.")),
        "notice: {:?}",
        harness.state().notice.as_ref().map(|n| n.text.clone())
    );
}

#[test]
fn create_tag_reports_a_failed_push() {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    harness.get_by_label("Push to remote").click();
    settle(&mut harness);
    // The push address changes after the dialog opened, so the captured address no longer matches.
    git(path, &["remote", "set-url", "--push", "origin", "/nonexistent"]);
    harness.get_by_label("Create and push").click();
    idle(&mut harness);

    assert!(git(path, &["tag", "--list"]).contains("v9.9.9"), "the tag stays created");
    wait(&mut harness, "the failed push notice", |h| {
        h.query_all_by_label_contains("Created tag v9.9.9, but could not push it").next().is_some()
    });
}

#[test]
fn no_push_option_without_remotes() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    new_tag_on_head(&mut harness, "v9.9.9");
    settle(&mut harness);
    assert!(harness.query_by_label("Push to remote").is_none(), "a repository without remotes offers no push");
    harness.get_by_label("OK").click();
    idle(&mut harness);
    assert!(git(path, &["tag", "--list"]).contains("v9.9.9"), "the tag is still created");
}

/// The test repository with a commit by Ana, and a new file staged for committing.
fn repository_with_a_co_author() -> tempfile::TempDir {
    let repo = repository();
    let path = repo.path();
    git(path, &["-c", "user.name=Ana", "-c", "user.email=ana@example.com", "commit", "-q", "--allow-empty", "-m", "Review the graph"]);
    std::fs::write(path.join("new.txt"), "new\n").unwrap();
    git(path, &["add", "--", "new.txt"]);
    repo
}

#[test]
fn trailers_menu_adds_a_co_author() {
    let repo = repository_with_a_co_author();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Add a new file");

    harness.get_by_label("Add trailers").click();
    wait(&mut harness, "the co-author row", |h| h.query_all_by_label("Co-authored-by: Ana <ana@example.com>").next().is_some());
    harness.get_all_by_label("Co-authored-by: Ana <ana@example.com>").last().expect("the co-author row").click();
    settle(&mut harness);
    assert_eq!(harness.state().repo().unwrap().draft.description, "Co-authored-by: Ana <ana@example.com>");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);
    wait(&mut harness, "the commit", |_| git(path, &["log", "-1", "--format=%s"]) == "Add a new file");
    let message = git(path, &["log", "-1", "--format=%B"]);
    assert!(message.ends_with("Co-authored-by: Ana <ana@example.com>"), "{message}");
    let trailers = git(path, &["log", "-1", "--format=%(trailers:key=Co-authored-by)"]);
    assert!(trailers.contains("Co-authored-by: Ana <ana@example.com>"), "{trailers}");
}

#[test]
fn trailers_menu_toggles_sign_off() {
    let repo = repository_with_a_co_author();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Add a new file");

    harness.get_by_label("Add trailers").click();
    let row = "Signed-off-by: Test <test@example.invalid>";
    wait(&mut harness, "the sign-off row", |h| h.query_all_by_label(row).next().is_some());
    harness.get_all_by_label(row).last().expect("the sign-off row").click();
    settle(&mut harness);
    assert_eq!(harness.state().repo().unwrap().draft.description, row);

    // The menu stays open, so the same row takes the line back out.
    harness.get_all_by_label(row).last().expect("the sign-off row").click();
    settle(&mut harness);
    assert_eq!(harness.state().repo().unwrap().draft.description, "");
}

#[test]
fn trailers_menu_leaves_out_the_current_user() {
    let repo = repository_with_a_co_author();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Add a new file");

    harness.get_by_label("Add trailers").click();
    wait(&mut harness, "the co-author rows", |h| h.query_all_by_label("Co-authored-by: Ana <ana@example.com>").next().is_some());
    // Test made the repository's own commits, so Test is never offered as a co-author.
    assert!(harness.query_all_by_label("Co-authored-by: Test <test@example.invalid>").next().is_none());
    assert!(harness.query_all_by_label("Signed-off-by: Test <test@example.invalid>").next().is_some());
}

/// Installs a `pre-commit` hook under the repository's `.git/hooks` that refuses every commit.
#[cfg(unix)]
fn refusing_pre_commit_hook(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let hook = path.join(".git").join("hooks").join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'lint: trailing space' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_hook_that_stops_the_commit_can_be_skipped_from_its_notice() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "hooked\n").unwrap();
    git(path, &["add", "notes.txt"]);
    refusing_pre_commit_hook(path);
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Hooked commit");

    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);
    wait(&mut harness, "the hook's notice", |h| has_label(h, "Commit without hooks"));
    assert!(shows(&harness, "A Git hook stopped the commit."));
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Add a second line", "nothing was committed");
    assert_eq!(harness.state().repo().unwrap().draft.summary, "Hooked commit", "the message is back in the box");

    harness.get_by_label("Commit without hooks").click();
    idle(&mut harness);
    wait(&mut harness, "the commit", |_| git(path, &["log", "-1", "--format=%s"]) == "Hooked commit");
    assert!(!has_label(&harness, "Commit without hooks"), "the notice is gone once the commit is made");
}

#[cfg(unix)]
#[test]
fn commit_options_skip_hooks_for_one_commit_only() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "skipped\n").unwrap();
    git(path, &["add", "notes.txt"]);
    refusing_pre_commit_hook(path);
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Skip the hook");

    harness.get_by_label("Commit options").click();
    settle(&mut harness);
    harness.get_by_label("Skip Git hooks").click();
    settle(&mut harness);
    assert!(harness.state().repo().unwrap().skip_hooks);
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(shows(&harness, "Git hooks are skipped for this commit"));

    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);
    wait(&mut harness, "the commit", |_| git(path, &["log", "-1", "--format=%s"]) == "Skip the hook");
    assert!(!harness.state().repo().unwrap().skip_hooks, "the option resets after the commit");
    assert!(!shows(&harness, "Git hooks are skipped for this commit"));
}

#[test]
fn saving_the_open_tabs_as_a_workspace_through_the_menu_keeps_tab_order() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    harness.state_mut().open(second.path().to_path_buf());
    loaded(&mut harness);

    harness.get_by_role_and_label(Role::Button, "Workspaces").click();
    settle(&mut harness);
    harness.get_by_label_contains("Save open tabs as workspace").click();
    wait(&mut harness, "the workspace name field", |h| h.query_by_role_and_label(Role::TextInput, "Workspace name").is_some());
    type_into(&mut harness, "Workspace name", "Client work");
    wait(&mut harness, "the OK button", |h| h.query_by_label("OK").is_some());
    harness.get_by_label("OK").click();
    idle(&mut harness);

    let saved = harness.state().settings.workspaces.clone();
    assert_eq!(saved.len(), 1, "one workspace is saved");
    assert_eq!(saved[0].name, "Client work");
    assert_eq!(saved[0].repositories.len(), 2);
    assert!(same_folder(&saved[0].repositories[0], first.path()), "the first tab is first");
    assert!(same_folder(&saved[0].repositories[1], second.path()), "the second tab is second");
}

#[test]
fn opening_a_workspace_skips_open_tabs_and_reports_a_missing_folder() {
    let first = repository();
    let second = repository();
    let gone = first.path().join("no-longer-here");
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_path = harness.state().repos[0].path.clone();
    let second_path = std::fs::canonicalize(second.path()).unwrap();
    harness
        .state_mut()
        .settings
        .workspaces
        .push(Workspace { name: "Client work".into(), repositories: vec![first_path.clone(), second_path, gone.clone()] });

    harness.get_by_role_and_label(Role::Button, "Workspaces").click();
    settle(&mut harness);
    harness.get_by_label_contains("Open workspace").click();
    settle(&mut harness);
    harness.get_by_label_contains("Client work").click();
    wait(&mut harness, "the workspace's second repository to open", |h| h.state().repos.len() == 2);
    idle(&mut harness);

    assert!(same_folder(&harness.state().repos[0].path, first.path()), "the open tab stays first");
    assert!(same_folder(&harness.state().repos[1].path, second.path()), "the missing folder is not a tab");
    let notice = harness.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(notice.contains("1 missing folder"), "one notice names the missing folder: {notice}");
    assert!(first.path().exists() && second.path().exists(), "no folder on disk changes");
}

#[test]
fn managing_workspaces_renames_and_deletes_them_and_leaves_folders_alone() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let repo_path = harness.state().repos[0].path.clone();
    harness.state_mut().settings.workspaces.push(Workspace { name: "Client work".into(), repositories: vec![repo_path] });

    harness.get_by_role_and_label(Role::Button, "Workspaces").click();
    settle(&mut harness);
    harness.get_by_label_contains("Manage workspaces").click();
    wait(&mut harness, "the rename button", |h| h.query_by_label("Rename Client work").is_some());
    harness.get_by_label("Rename Client work").click();
    wait(&mut harness, "the name field", |h| h.query_by_role_and_label(Role::TextInput, "Name of Client work").is_some());
    harness.get_by_role_and_label(Role::TextInput, "Name of Client work").focus();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.get_by_role_and_label(Role::TextInput, "Name of Client work").type_text("Clients");
    harness.step();
    harness.get_by_label("Rename").click();
    wait(&mut harness, "the rename", |h| h.state().settings.workspaces.first().is_some_and(|w| w.name == "Clients"));

    harness.get_by_label("Delete Clients").click();
    wait(&mut harness, "the delete confirmation", |h| h.query_by_label("Delete").is_some());
    harness.get_by_label("Delete").click();
    wait(&mut harness, "the workspace to be deleted", |h| h.state().settings.workspaces.is_empty());
    assert!(repo.path().exists(), "deleting a workspace leaves its folder on disk");
    assert_eq!(harness.state().repos.len(), 1, "and its open tab stays open");
}

#[test]
fn sign_this_commit_shows_only_with_a_signing_setup_and_resets_after_a_commit() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "unsigned\n").unwrap();
    git(path, &["add", "notes.txt"]);
    // Without any signing setup the options menu has no toggle.
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the signing setup", |h| h.state().repo().is_some_and(|repo| repo.signing.is_some()));
    type_into(&mut harness, "Commit summary", "Plain commit");
    harness.get_by_label("Commit options").click();
    settle(&mut harness);
    assert!(!has_label(&harness, "Sign this commit"), "no signing setup, so no toggle");
    harness.key_press(Key::Escape);
    settle(&mut harness);
    drop(harness);

    // commit.gpgsign signs by default, so the toggle is there and starts ticked. Unticking it makes
    // this one commit unsigned, without signing anything, and the choice resets afterwards.
    git(path, &["config", "commit.gpgsign", "true"]);
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the signing setup", |h| h.state().repo().is_some_and(|repo| repo.signing.is_some()));
    type_into(&mut harness, "Commit summary", "Unsigned on purpose");
    harness.get_by_label("Commit options").click();
    settle(&mut harness);
    assert!(has_label(&harness, "Sign this commit"), "a signing setup shows the toggle");
    harness.get_by_role_and_label(Role::CheckBox, "Sign this commit").click();
    settle(&mut harness);
    assert_eq!(harness.state().repo().unwrap().sign_override, Some(false));
    harness.key_press(Key::Escape);
    settle(&mut harness);

    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);
    wait(&mut harness, "the commit", |_| git(path, &["log", "-1", "--format=%s"]) == "Unsigned on purpose");
    assert!(!git(path, &["cat-file", "commit", "HEAD"]).contains("gpgsig"), "the commit is not signed");
    assert_eq!(harness.state().repo().unwrap().sign_override, None, "the choice resets after the commit");
}

#[cfg(unix)]
#[test]
fn a_commit_git_cannot_sign_is_refused_with_the_signing_notice() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "unsignable\n").unwrap();
    git(path, &["add", "notes.txt"]);
    // A signing key that does not exist, so Git cannot sign.
    git(path, &["config", "commit.gpgsign", "true"]);
    git(path, &["config", "gpg.format", "ssh"]);
    git(path, &["config", "user.signingkey", "/nonexistent/nicegit-test-key"]);
    let before = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Cannot sign");

    wait(&mut harness, "the commit button", |h| has_label(h, "Commit 1 file to main"));
    harness.get_by_label_contains("Commit 1 file to main").click();
    idle(&mut harness);

    let notice = harness.state().notice.as_ref().expect("a notice explains the failure");
    assert_eq!(notice.text, nicegit_core::models::COMMIT_NOT_SIGNED);
    assert!(notice.is_error && notice.detail.is_some(), "Git's explanation is kept as the detail");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), before, "nothing was committed");
    assert_eq!(harness.state().repo().unwrap().draft.summary, "Cannot sign", "the message comes back to the commit box");
}

#[test]
fn an_error_notice_expands_to_show_its_whole_message_and_git_output() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.state_mut().notice = Some(crate::app::Notice {
        text: "Could not push main.".into(),
        is_error: true,
        action: None,
        detail: Some("fatal: the remote end hung up unexpectedly\nerror: failed to push some refs".into()),
    });
    settle(&mut harness);
    assert!(!shows(&harness, "failed to push some refs"), "Git's output starts hidden");

    harness.get_by_label_contains("Show details").click();
    settle(&mut harness);
    assert!(shows(&harness, "Error details"), "the details panel opens");
    assert!(shows(&harness, "failed to push some refs"), "Git's whole output is shown");

    harness.get_by_label_contains("Hide details").click();
    settle(&mut harness);
    assert!(!shows(&harness, "Error details"), "the details panel closes");
}

#[test]
fn the_plus_beside_open_tabs_offers_to_open_clone_or_create_a_repository() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.get_by_label("Open, clone or create a repository").click();
    wait(&mut harness, "the menu", |h| shows(h, "Clone repository…"));
    assert!(shows(&harness, "Open repository…") && shows(&harness, "New repository…"));
    harness.get_by_label_contains("Clone repository…").click();
    wait(&mut harness, "the clone dialog", |h| h.state().dialog.is_some());
}

#[test]
fn greyed_out_branch_menu_items_say_why() {
    // With no remote, the current branch's Push and Pull are disabled and say what to do.
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.get_all_by_label("main").next().expect("the main branch row").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("  Push").hover();
    wait(&mut harness, "the reason Push is disabled", |h| shows(h, "Add a remote to push to"));
    harness.get_by_label_contains("  Pull").hover();
    wait(&mut harness, "the reason Pull is disabled", |h| shows(h, "has no upstream to pull from"));
}
