//! Every window's title bar spans its full width. A window whose contents are wider than the
//! width it was given grows to fit them, but its title bar keeps the given width, so the close
//! button stops short of the window's right edge. These tests open each window and compare that
//! gap with the one every correctly sized window has.

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

use crate::app::NiceGitApp;
use crate::ui_tests::*;

/// Commands that run Git or change the app rather than open a window.
const NOT_WINDOWS: &[&str] = &[
    "Fetch",
    "Pull",
    "Push",
    "Force push",
    "Refresh",
    "Quit",
    "Undo",
    "Redo",
    "Pop stash",
    "Toggle terminal",
    "Restart",
    // These reach outside the app: a web browser, a native file picker, a shell, or the network.
    // On a Windows runner a browser or dialog left running slows every test that follows.
    "Report a problem",
    "Request a feature",
    "Check for updates",
    "Open repository",
    "Find repositories in a folder",
    "Apply patch",
    "Show terminal",
    // Not windows, and they change the repository.
    "Stage all changes",
    "Switch to ",
    "Remember conflict resolutions",
];

/// The distance from each open window's close button to the window's right edge, by window.
fn close_button_gaps(harness: &Harness<'static, NiceGitApp>) -> Vec<(String, f32)> {
    let areas: Vec<(egui::Id, egui::Rect)> = harness.ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| layer.order == egui::Order::Middle)
            .filter_map(|layer| m.area_rect(layer.id).map(|rect| (layer.id, rect)))
            .collect()
    });
    harness
        .query_all_by_label("Close window")
        .filter_map(|close| {
            let close = close.rect();
            // The window whose title bar holds the button: the narrowest one containing it near its top.
            areas
                .iter()
                .filter(|(_, area)| area.contains(close.center()) && close.center().y - area.top() < 40.0)
                .min_by(|a, b| a.1.width().total_cmp(&b.1.width()))
                .map(|(id, area)| (format!("{id:?}"), area.right() - close.right()))
        })
        .collect()
}

/// Asserts that every open window's close button sits `expected` from its right edge.
fn assert_full_title_bars(harness: &Harness<'static, NiceGitApp>, what: &str, expected: f32) {
    for (window, gap) in close_button_gaps(harness) {
        assert!((gap - expected).abs() < 1.0, "{what}: {window}'s close button is {gap:.1} from its right edge, not {expected:.1}, so its contents are wider than its title bar");
    }
}

/// The gap a correctly sized window has, measured on the Profiles window.
fn standard_gap(harness: &mut Harness<'static, NiceGitApp>) -> f32 {
    harness.state_mut().show_profiles = true;
    harness.run_steps(8);
    let gaps = close_button_gaps(harness);
    harness.state_mut().show_profiles = false;
    harness.run_steps(3);
    gaps.first().expect("the Profiles window is open").1
}

#[test]
fn every_palette_window_has_a_full_width_title_bar() {
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "changed\n").unwrap();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let expected = standard_gap(&mut harness);
    for title in harness.state().palette_command_titles() {
        if NOT_WINDOWS.iter().any(|skip| title.starts_with(skip)) {
            continue;
        }
        let ctx = harness.ctx.clone();
        harness.state_mut().run_palette_command(&title, &ctx);
        harness.run_steps(8);
        assert_full_title_bars(&harness, &title, expected);
        let state = harness.state_mut();
        state.show_settings = false;
        state.show_whats_new = false;
        state.show_shortcuts = false;
        state.palette = None;
        state.dialog = None;
        state.tools.clear();
        harness.run_steps(3);
    }
}

#[test]
fn tool_windows_opened_from_a_file_or_commit_have_full_width_title_bars() {
    let repo = repository();
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let tip = head.trim().to_string();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let expected = standard_gap(&mut harness);
    let snapshot = harness.state().snapshot().cloned().expect("a snapshot");
    let tools: Vec<(&str, Box<dyn crate::tools::ToolWindow>)> = vec![
        ("Blame", Box::new(crate::tools::blame::BlameWindow::new("notes.txt".into(), None))),
        ("File history", Box::new(crate::tools::file_history::FileHistoryWindow::new("notes.txt".into()))),
        ("Branch compare", Box::new(crate::tools::branch_compare::BranchCompareWindow::new("feature".into(), tip.clone(), "main".into()))),
        ("Split commit", Box::new(crate::tools::split_commit::SplitWindow::new(&tip, "Add a second line", &snapshot))),
    ];
    for (name, tool) in tools {
        harness.state_mut().open_tool(tool);
        harness.run_steps(8);
        assert_full_title_bars(&harness, name, expected);
        harness.state_mut().tools.clear();
        harness.run_steps(3);
    }
    harness.state_mut().show_workspaces = true;
    harness.run_steps(8);
    assert_full_title_bars(&harness, "Workspaces", expected);
}

#[test]
fn shortcut_navigation_brings_the_last_group_into_a_short_window() {
    use egui::accesskit::Role;
    let repo = repository();
    let mut h = open(repo.path());
    loaded(&mut h);
    h.set_size(egui::vec2(900., 640.));
    h.state_mut().show_shortcuts = true;
    h.run_steps(8);
    h.get_by_role_and_label(Role::Button, "Committing").click();
    h.run_steps(10);
    let last = h.get_by_label("Save in the built-in editor").rect();
    assert!(h.ctx.content_rect().contains_rect(last), "{last:?}");
    h.get_by_role_and_label(Role::Button, "Anywhere").click();
    h.run_steps(10);
    assert!(h.ctx.content_rect().contains_rect(h.get_by_label("F8").rect()));
}
