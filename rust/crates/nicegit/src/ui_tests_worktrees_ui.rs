//! Interface tests for linked worktrees across the main window: the sidebar's status and menus,
//! the toolbar's worktree picker, branches checked out elsewhere, and the commit menu's
//! "Create worktree here…". They click through the real window and check the repository Git holds.

use std::path::Path;

use egui::{Modifiers, PointerButton};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::ui_tests::*;

/// Adds a linked worktree on a new branch in `folder`, with no changes.
fn add_worktree(repo: &Path, folder: &Path, branch: &str) {
    git(repo, &["worktree", "add", "-q", "-b", branch, &folder.to_string_lossy()]);
}

/// Right-clicks the node at `nth` among those labelled `label`, which opens its context menu. A
/// branch's row comes before the worktree row of the same name, so `nth` picks which one.
fn secondary_click(harness: &mut Harness<'static, NiceGitApp>, label: &str, nth: usize) {
    let at = harness.get_all_by_label(label).nth(nth).expect("the row").rect().center();
    harness.hover_at(at);
    harness.event(egui::Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE });
    harness.event(egui::Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE });
    settle(harness);
}

/// The toolbar's picker buttons are the caret labels in the top strip, left to right: Repository,
/// Branch, then Worktree.
fn click_worktree_picker(harness: &mut Harness<'static, NiceGitApp>) {
    let mut carets: Vec<_> = harness.query_all_by_label_contains(icon::CARET_DOWN).collect();
    let top = carets.iter().map(|node| node.rect().min.y).fold(f32::MAX, f32::min);
    carets.retain(|node| node.rect().min.y < top + 30.0);
    carets.sort_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x));
    carets.get(2).expect("the worktree picker").click();
    settle(harness);
}

#[test]
fn the_sidebar_worktree_row_shows_its_change_count() {
    let repo = repository();
    let parent = temp_dir();
    let linked = parent.path().join("scratch-desk");
    add_worktree(repo.path(), &linked, "scratch-work");
    std::fs::write(linked.join("draft.txt"), "draft\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    let mark = format!("{} 1", icon::PENCIL_SIMPLE);
    wait(&mut harness, "the change count", |h| has_label(h, &mark));
}

#[test]
fn lock_and_unlock_a_worktree_from_the_sidebar_menu() {
    let repo = repository();
    let parent = temp_dir();
    add_worktree(repo.path(), &parent.path().join("lockable"), "lockable-work");
    let mut harness = open(repo.path());
    loaded(&mut harness);

    secondary_click(&mut harness, "lockable-work", 1);
    harness.get_by_label(&format!("{}  Lock", icon::LOCK)).click();
    idle(&mut harness);
    let listing = git(repo.path(), &["worktree", "list", "--porcelain"]);
    assert!(listing.lines().any(|line| line == "locked" || line.starts_with("locked ")), "the worktree is locked: {listing}");
    wait(&mut harness, "the lock to be read", |h| h.state().snapshot().is_some_and(|s| s.worktrees.iter().any(|w| w.is_locked)));

    secondary_click(&mut harness, "lockable-work", 1);
    harness.get_by_label(&format!("{}  Unlock", icon::LOCK_OPEN)).click();
    idle(&mut harness);
    let listing = git(repo.path(), &["worktree", "list", "--porcelain"]);
    assert!(!listing.lines().any(|line| line == "locked" || line.starts_with("locked ")), "the worktree is unlocked: {listing}");
}

#[test]
fn the_toolbar_worktree_picker_appears_with_a_second_worktree() {
    let repo = repository();
    let parent = temp_dir();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(harness.query_by_label("Worktree").is_none(), "no picker without a linked worktree");
    drop(harness);

    add_worktree(repo.path(), &parent.path().join("side-desk"), "side-work");
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(harness.query_by_label("Worktree").is_some(), "the picker appears with two worktrees");

    // The sidebar's worktree row names the folder too, so the menu adds a second mention.
    let before = harness.query_all_by_label_contains("side-desk").count();
    click_worktree_picker(&mut harness);
    assert_eq!(harness.query_all_by_label_contains("side-desk").count(), before + 1, "the menu lists the linked folder");
}

#[test]
fn a_branch_checked_out_elsewhere_offers_its_worktree_instead_of_a_new_one() {
    let repo = repository();
    let parent = temp_dir();
    add_worktree(repo.path(), &parent.path().join("elsewhere"), "elsewhere-work");
    let mut harness = open(repo.path());
    loaded(&mut harness);

    // The branch row comes before the worktree row of the same name.
    secondary_click(&mut harness, "elsewhere-work", 0);
    let open_its = format!("{}  Open its worktree", icon::FOLDERS);
    assert!(harness.query_by_label(&open_its).is_some(), "the branch offers its worktree");
    assert!(
        harness.query_by_label(&format!("{}  Create worktree…", icon::FOLDERS)).is_none(),
        "Create worktree is not offered for a branch that is checked out"
    );
}

#[test]
fn the_commit_menu_creates_a_worktree_at_the_commit() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    // A commit row is named by its subject.
    secondary_click(&mut harness, "Add a second line", 0);
    harness.get_by_label(&format!("{}  Create worktree here…", icon::FOLDERS)).click();
    wait(&mut harness, "the worktree window", |h| h.state().tools.iter().any(|t| t.id() == "worktrees"));
}
