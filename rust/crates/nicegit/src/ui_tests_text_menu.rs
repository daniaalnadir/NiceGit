//! Interface tests for the right-click menu of text fields: Cut, Copy, Paste and Select All.

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

use crate::app::NiceGitApp;
use crate::ui::dialogs::Dialog;
use crate::ui::text_menu::TEST_CLIPBOARD;
use crate::ui_tests::*;

type App = Harness<'static, NiceGitApp>;

const ADDRESS: &str = "Repository URL or local path";

/// Opens the Clone dialog, whose address field the tests use.
fn clone_dialog() -> (tempfile::TempDir, App) {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    repository_menu(&mut harness, &folder_name(repo.path()), "Clone repository");
    wait(&mut harness, "the clone dialog", |h| h.state().dialog.is_some());
    settle(&mut harness);
    (repo, harness)
}

/// The text in the Clone dialog's address field.
fn address(harness: &App) -> String {
    match &harness.state().dialog {
        Some(Dialog::Input { value, .. }) => value.clone(),
        _ => panic!("the clone dialog is open"),
    }
}

/// Right-clicks the address field and chooses `item` from its menu. Returns any text the app
/// copied meanwhile.
fn choose(harness: &mut App, item: &str) -> Option<String> {
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, ADDRESS).click_secondary();
    wait(harness, "the text field menu", |h| h.query_by_label_contains("Select All").is_some());
    harness.get_by_label_contains(item).click();
    let mut copied = None;
    for _ in 0..10 {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
    }
    wait(harness, "the menu to close", |h| h.query_by_label_contains("Select All").is_none());
    settle(harness);
    copied
}

#[test]
fn paste_a_clone_address_from_the_right_click_menu() {
    let (_repo, mut harness) = clone_dialog();
    TEST_CLIPBOARD.with(|text| *text.borrow_mut() = Some("https://github.com/octocat/Hello-World.git".into()));

    let _ = choose(&mut harness, "Paste");
    assert_eq!(address(&harness), "https://github.com/octocat/Hello-World.git");
}

#[test]
fn select_all_then_copy_and_cut_from_the_right_click_menu() {
    let (_repo, mut harness) = clone_dialog();
    type_into(&mut harness, ADDRESS, "https://example.com/team/app.git");
    settle(&mut harness);

    // With nothing selected, Cut and Copy are unavailable.
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, ADDRESS).click_secondary();
    wait(&mut harness, "the text field menu", |h| h.query_by_label_contains("Select All").is_some());
    assert!(harness.get_by_label_contains("Copy").accesskit_node().is_disabled(), "Copy needs a selection");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert!(harness.query_by_label_contains("Select All").is_none(), "Escape closes the menu");
    assert!(harness.state().dialog.is_some(), "and only the menu, not the dialog behind it");

    let _ = choose(&mut harness, "Select All");
    let copied = choose(&mut harness, "Copy");
    assert_eq!(copied.as_deref(), Some("https://example.com/team/app.git"));
    assert_eq!(address(&harness), "https://example.com/team/app.git", "Copy leaves the text");

    // The right-click that opens the menu keeps the selection, so Cut acts on it.
    let cut = choose(&mut harness, "Cut");
    assert_eq!(cut.as_deref(), Some("https://example.com/team/app.git"), "Cut copies the text");
    assert_eq!(address(&harness), "", "Cut removes the selected text");
}
