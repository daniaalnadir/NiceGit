//! Interface tests for the Worktrees window: creating a worktree on a new branch, reading each
//! card's status, locking and unlocking, removing a dirty worktree through its snapshot, and
//! moving a worktree. They open the window from the repository menu and click through it, then
//! check the repository Git holds. They use the helpers in `ui_tests`.

use std::path::Path;

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

use crate::app::NiceGitApp;
use crate::ui_tests::*;

/// Opens the Worktrees window from the repository menu and waits for it to draw.
fn open_worktrees(harness: &mut Harness<'static, NiceGitApp>, repo: &Path) {
    repository_menu(harness, &folder_name(repo), "Worktrees…");
    wait(harness, "the worktree window", |h| h.state().tools.iter().any(|t| t.id() == "worktrees"));
    settle(harness);
}

/// Adds a linked worktree on a new branch in a folder beside `parent`, with no changes.
fn linked_worktree(repo: &Path, parent: &Path, branch: &str) -> std::path::PathBuf {
    let folder = parent.join(branch);
    git(repo, &["worktree", "add", "-b", branch, folder.to_str().expect("utf-8 path")]);
    folder
}

/// Scrolls the control whose label contains `label` into view, then clicks it. The window's
/// lower sections sit below its default height, so their controls need scrolling to.
fn click_contains(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    harness.get_by_label_contains(label).scroll_to_me();
    harness.run_steps(3);
    harness.get_by_label_contains(label).click();
}

/// Like `click_contains`, for a control whose label is exactly `label`.
fn click_exact(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run_steps(3);
    harness.get_by_label(label).click();
}

/// Scrolls the last control labelled exactly `label` into view, waits until it has stopped
/// moving, then clicks it. Cards grow when their status arrives in the background, which can push
/// the last card down between the scroll and the click on a slower machine.
fn click_last_still(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    harness.get_all_by_label(label).last().unwrap_or_else(|| panic!("no control labelled {label}")).scroll_to_me();
    let last = std::cell::Cell::new(None::<egui::Rect>);
    let still = std::cell::Cell::new(0u32);
    wait(harness, &format!("\"{label}\" to stop moving"), |h| {
        let now = h.query_all_by_label(label).last().map(|node| node.rect());
        still.set(if now.is_some() && now == last.get() { still.get() + 1 } else { 0 });
        last.set(now);
        still.get() >= 3
    });
    harness.get_all_by_label(label).last().unwrap_or_else(|| panic!("no control labelled {label}")).click();
    settle(harness);
}

/// Fills the text field labelled `label` with `text`, retrying until the field holds it: on a slow
/// runner a dialog that has just opened can drop keystrokes while it lays itself out.
fn fill(harness: &mut Harness<'static, NiceGitApp>, label: &str, text: &str) {
    let value = |h: &Harness<'static, NiceGitApp>| {
        h.query_by_role_and_label(egui::accesskit::Role::TextInput, label)
            .and_then(|node| node.accesskit_node().value().map(|value| value.to_string()))
            .unwrap_or_default()
    };
    for _ in 0..5 {
        replace_text(harness, label, text);
        settle(harness);
        if value(harness) == text {
            return;
        }
    }
    panic!("the field {label} holds {:?}, not {text:?}", value(harness));
}

/// Opens the More menu of the last card (the main worktree is listed first), then clicks `item`.
/// The click is retried if the menu does not show, as a click that lands mid-layout is lost.
fn more_item(harness: &mut Harness<'static, NiceGitApp>, item: &str) {
    let more = format!("{}  More", egui_phosphor::regular::DOTS_THREE);
    for _ in 0..5 {
        if harness.query_all_by_label_contains(item).next().is_some() {
            break;
        }
        click_last_still(harness, &more);
        // A slow runner can show the menu a few frames late; clicking More again then would close
        // it, so give it time to appear before retrying.
        let start = std::time::Instant::now();
        while harness.query_all_by_label_contains(item).next().is_none() && start.elapsed() < std::time::Duration::from_secs(2) {
            harness.step();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    click_contains(harness, item);
    settle(harness);
}

/// Chooses `item` from the More menu until the dialog with the text field `field` opens. A click
/// on the menu item can also be lost on a slow runner, which closes the menu without opening it.
fn more_dialog(harness: &mut Harness<'static, NiceGitApp>, item: &str, field: &str) {
    let open = |h: &Harness<'static, NiceGitApp>| h.query_by_role_and_label(egui::accesskit::Role::TextInput, field).is_some();
    for _ in 0..5 {
        more_item(harness, item);
        let start = std::time::Instant::now();
        while !open(harness) && start.elapsed() < std::time::Duration::from_secs(2) {
            harness.step();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if open(harness) {
            settle(harness);
            return;
        }
        harness.key_press(egui::Key::Escape);
        settle(harness);
    }
    panic!("choosing {item} did not open its dialog");
}

#[test]
fn create_a_worktree_on_a_new_branch_from_the_interface() {
    let repo = repository();
    let parent = temp_dir();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_worktrees(&mut harness, repo.path());

    click_exact(&mut harness, "New branch");
    settle(&mut harness);
    type_into(&mut harness, "Branch name", "fresh-line");
    replace_text(&mut harness, "Parent folder", &parent.path().display().to_string());
    settle(&mut harness);
    // On a slow runner a click can land before the button is ready, and `idle` then returns at
    // once because nothing started; it failed this way on Windows CI. Wait until the button is
    // enabled, click it, and wait for the folder itself.
    let created = parent.path().join("fresh-line");
    wait(&mut harness, "Create worktree to be enabled", |h| enabled(h, "Create worktree"));
    click_contains(&mut harness, "Create worktree");
    wait(&mut harness, "the worktree folder to be created", |_| created.is_dir());
    idle(&mut harness);
    assert!(git(repo.path(), &["worktree", "list"]).contains("[fresh-line]"), "the worktree is listed");
    assert!(!git(repo.path(), &["branch", "--list", "fresh-line"]).is_empty(), "the new branch exists");
    assert!(harness.state().notice.as_ref().is_some_and(|n| n.text.starts_with("Created a worktree for fresh-line")));
}

#[test]
fn the_worktree_card_shows_its_live_status() {
    let repo = repository();
    let parent = temp_dir();
    let linked = linked_worktree(repo.path(), parent.path(), "linked-work");
    std::fs::write(linked.join("scratch.txt"), "draft\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_worktrees(&mut harness, repo.path());

    wait(&mut harness, "the status to be read", |h| h.query_all_by_label_contains("1 untracked").next().is_some());
    assert!(harness.query_all_by_label_contains("linked-work").next().is_some(), "the branch is shown on its card");
}

#[test]
fn lock_a_worktree_with_a_reason_then_unlock_it() {
    let repo = repository();
    let parent = temp_dir();
    linked_worktree(repo.path(), parent.path(), "parked-work");
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_worktrees(&mut harness, repo.path());
    wait(&mut harness, "the status to be read", |h| h.query_all_by_label_contains("Clean").next().is_some());

    more_dialog(&mut harness, "Lock…", "Why it is locked (optional)");
    fill(&mut harness, "Why it is locked (optional)", "parked for review");
    settle(&mut harness);
    click_exact(&mut harness, "Lock");
    idle(&mut harness);
    assert!(git(repo.path(), &["worktree", "list", "--porcelain"]).contains("locked parked for review"), "the worktree is locked");
    assert!(harness.state().notice.as_ref().is_some_and(|n| n.text == "Locked the worktree."));

    more_item(&mut harness, "Unlock");
    idle(&mut harness);
    // The folder name itself contains "locked" in the path, so look for the attribute line only.
    let listing = git(repo.path(), &["worktree", "list", "--porcelain"]);
    assert!(!listing.lines().any(|line| line == "locked" || line.starts_with("locked ")), "the worktree is unlocked: {listing}");
    assert!(harness.state().notice.as_ref().is_some_and(|n| n.text == "Unlocked the worktree."));
}

#[test]
fn removing_a_dirty_worktree_saves_a_snapshot_first() {
    let repo = repository();
    let parent = temp_dir();
    let linked = linked_worktree(repo.path(), parent.path(), "dirty-work");
    std::fs::write(linked.join("draft.txt"), "unsaved\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_worktrees(&mut harness, repo.path());
    wait(&mut harness, "the status to be read", |h| h.query_all_by_label_contains("1 untracked").next().is_some());

    let remove = format!("{}  Remove", egui_phosphor::regular::TRASH);
    // A click that lands while the card is still resizing is lost, so retry until the
    // confirmation opens.
    for _ in 0..5 {
        if harness.query_by_label_contains("Save snapshot and remove").is_some() {
            break;
        }
        click_last_still(&mut harness, &remove);
        let start = std::time::Instant::now();
        while harness.query_by_label_contains("Save snapshot and remove").is_none() && start.elapsed() < std::time::Duration::from_secs(2) {
            harness.step();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    wait(&mut harness, "the snapshot button to be enabled", |h| enabled(h, "Save snapshot and remove"));
    click_contains(&mut harness, "Save snapshot and remove");
    idle(&mut harness);

    assert!(!linked.exists(), "the worktree folder is gone");
    assert!(!git(repo.path(), &["for-each-ref", "refs/nicegit/snapshots"]).is_empty(), "the files were saved as a snapshot");
    assert!(harness.state().notice.as_ref().is_some_and(|n| n.text.contains("saved its files as a snapshot")));
}

#[test]
fn move_a_worktree_to_a_new_parent_folder() {
    let repo = repository();
    let parent = temp_dir();
    let destination_parent = temp_dir();
    let linked = linked_worktree(repo.path(), parent.path(), "moving-work");
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_worktrees(&mut harness, repo.path());
    wait(&mut harness, "the status to be read", |h| h.query_all_by_label_contains("Clean").next().is_some());

    more_dialog(&mut harness, "Move…", "New parent folder");
    fill(&mut harness, "New parent folder", &destination_parent.path().display().to_string());
    fill(&mut harness, "New folder name", "relocated");
    settle(&mut harness);
    click_exact(&mut harness, "Move");
    idle(&mut harness);

    let moved = destination_parent.path().join("relocated");
    assert!(!linked.exists(), "the old folder is gone");
    assert!(moved.is_dir(), "the worktree is in its new folder");
    let listing = git(repo.path(), &["worktree", "list", "--porcelain"]);
    // Git writes forward slashes on Windows, and canonical paths there carry a `\\?\` prefix, so
    // compare the listed folder's name rather than the whole path.
    assert!(
        listing.lines().any(|line| line.starts_with("worktree ") && line.ends_with("/relocated")),
        "Git lists the new folder: {listing}"
    );
}
