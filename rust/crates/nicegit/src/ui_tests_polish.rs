//! Interface tests for the interface polish: Git's file headers hidden in diffs, the Settings
//! section list, and quiet empty sidebar sections.

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

use crate::ui_tests::*;
use crate::ui_tests_more::wait_for_stageable_lines;

#[test]
fn a_files_diff_hides_gits_header_lines() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait_for_stageable_lines(&mut harness);
    // The changed lines show, but none of Git's bookkeeping above them.
    assert!(harness.query_by_label_contains("Added line 2").is_some(), "the change shows");
    for header in ["diff --git", "index ", "--- a/", "+++ b/"] {
        assert!(harness.query_by_label_contains(header).is_none(), "{header} is hidden");
    }
}

#[test]
fn the_settings_list_jumps_to_a_part() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    harness.state_mut().show_settings = true;
    settle(&mut harness);
    harness.run_steps(4);
    // The version line sits under the scrolling settings, so anything below it is out of view.
    let footer = harness.get_by_label(&format!("NiceGit {}", env!("CARGO_PKG_VERSION"))).rect();
    let below = |h: &egui_kittest::Harness<'static, crate::app::NiceGitApp>| h.get_by_label("Reduce motion").rect().top() > footer.top();
    assert!(below(&harness), "Accessibility starts out of view at the end of Settings");
    harness.get_by_role_and_label(Role::Button, "Accessibility").click();
    harness.run_steps(6);
    assert!(!below(&harness), "the list scrolled Accessibility into view");
}

#[test]
fn empty_sidebar_sections_offer_their_action_as_a_quiet_link() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    // No remote and no stashes: each section names what it is missing and offers one link.
    assert!(harness.query_by_label("No stashes").is_some());
    harness.get_by_label_contains("Add a remote").click();
    wait(&mut harness, "repository settings", |h| h.query_by_label_contains("Remotes").is_some());
}
