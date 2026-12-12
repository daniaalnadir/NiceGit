//! Interface tests for the remaining details of Mac app features (round two), built on the helpers in
//! `ui_tests`.

#![allow(unused_imports)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use egui::accesskit::{Role, Toggled};
use egui::{Key, Modifiers};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::Harness;
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::ui_tests::*;
use crate::ui_tests_more::publish_to_bare;

type App = Harness<'static, NiceGitApp>;

/// The key eframe stores egui's own memory under. Panel sizes live in that memory, so a relaunch
/// must carry it across as well as the app's settings.
const EGUI_MEMORY_KEY: &str = "egui";

/// Saved app state held in memory, standing in for the platform's storage between launches.
#[derive(Clone, Default)]
struct MemoryStorage(std::collections::HashMap<String, String>);

impl eframe::Storage for MemoryStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_string(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

/// Opens the repository as a relaunched app, given what the previous run saved. The copy is
/// leaked so the harness can own it for the whole test, as `open` does for its folder.
fn relaunch(path: &Path, saved: &MemoryStorage) -> App {
    let storage: &'static MemoryStorage = Box::leak(Box::new(saved.clone()));
    let path = path.to_path_buf();
    Harness::builder().with_size(egui::vec2(1440.0, 900.0)).build_eframe(move |cc| {
        cc.storage = Some(storage as &dyn eframe::Storage);
        // eframe restores egui's memory before the app starts; the harness does not, so do it here.
        if let Some(memory) = eframe::get_value::<egui::Memory>(storage, EGUI_MEMORY_KEY) {
            cc.egui_ctx.memory_mut(|m| *m = memory);
        }
        NiceGitApp::new(cc, Some(path))
    })
}

/// Whether any widget's label contains `text`.
fn shows(harness: &App, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

/// Replaces the text in the field with this accessible label.
fn replace_text(harness: &mut App, label: &str, text: &str) {
    harness.get_by_role_and_label(Role::TextInput, label).focus();
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.step();
    harness.get_by_role_and_label(Role::TextInput, label).type_text(text);
    harness.step();
}

/// Writes a file and commits it, with the test repository's identity.
fn commit_file(dir: &Path, file: &str, contents: &str, message: &str) {
    std::fs::write(dir.join(file), contents).unwrap();
    git(dir, &["add", "--", file]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// Commits a change to notes.txt as another author.
fn commit_as(dir: &Path, name: &str, email: &str, contents: &str, message: &str) {
    std::fs::write(dir.join("notes.txt"), contents).unwrap();
    let name = format!("user.name={name}");
    let email = format!("user.email={email}");
    git(dir, &["-c", name.as_str(), "-c", email.as_str(), "commit", "-qam", message]);
}

/// Whether the diff for the selected change has loaded.
fn diff_loaded(harness: &App) -> bool {
    harness.state().repo().is_some_and(|r| !r.diff_loading && r.diff.is_some())
}

/// The current width of a panel, as egui remembers it.
fn panel_width(harness: &App, panel: &str) -> f32 {
    egui::containers::panel::PanelState::load(&harness.ctx, crate::app::panel_id(&harness.ctx, panel))
        .map(|state| state.size().x)
        .unwrap_or_default()
}

/// Drags a panel's edge by `dx` points with the pointer, as a person does. `right_edge` picks the
/// edge a right-hand or left-hand panel is resized from.
fn drag_panel_edge(harness: &mut App, panel: &str, right_edge: bool, dx: f32) {
    let state = egui::containers::panel::PanelState::load(&harness.ctx, crate::app::panel_id(&harness.ctx, panel)).expect("panel shown");
    let edge = if right_edge { state.outer_rect.right_center() } else { state.outer_rect.left_center() };
    let press = |down: bool, pos: egui::Pos2| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    };
    harness.hover_at(edge);
    harness.step();
    harness.event(press(true, edge));
    harness.step();
    for step in 1..=10 {
        harness.event(egui::Event::PointerMoved(edge + egui::vec2(dx * step as f32 / 10.0, 0.0)));
        harness.step();
    }
    harness.event(press(false, edge + egui::vec2(dx, 0.0)));
    settle(harness);
}

/// The commit subjects of the four commits in the filter test, in graph order.
const FILTER_SUBJECTS: [&str; 4] = ["Start the notes", "Add a second line", "Tidy the margins", "Reword the title"];

/// Which of the filter test's commit subjects the history currently shows.
fn visible_subjects(harness: &App) -> Vec<&'static str> {
    FILTER_SUBJECTS.into_iter().filter(|subject| harness.query_by_label(subject).is_some()).collect()
}

#[test]
fn the_history_filter_matches_author_hash_and_reference_names() {
    let repo = repository();
    let path = repo.path();
    commit_as(path, "Alice Rivers", "alice@example.invalid", "first\nsecond\nmargins\n", "Tidy the margins");
    git(path, &["tag", "v1.0"]);
    git(path, &["branch", "release/2.0"]);
    commit_as(path, "Bo Lindqvist", "bo@example.invalid", "first\nthird\nmargins\n", "Reword the title");
    let reworded = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    assert_eq!(visible_subjects(&harness), FILTER_SUBJECTS, "every loaded commit is shown with no filter");

    // The author's name, in another case, names the commits they made and no others.
    replace_text(&mut harness, "Filter loaded commits", "ALICE RIVERS");
    harness.run_steps(3);
    assert_eq!(visible_subjects(&harness), ["Tidy the margins"], "matches the author name, ignoring case");

    replace_text(&mut harness, "Filter loaded commits", "bo lindqvist");
    harness.run_steps(3);
    assert_eq!(visible_subjects(&harness), ["Reword the title"], "matches another author's name");

    // The start of a commit's full ID finds that commit.
    replace_text(&mut harness, "Filter loaded commits", &reworded[..10]);
    harness.run_steps(3);
    assert_eq!(visible_subjects(&harness), ["Reword the title"], "matches a commit ID prefix");

    // Tags and branches are matched by name, though neither appears in the subject.
    replace_text(&mut harness, "Filter loaded commits", "v1.0");
    harness.run_steps(3);
    assert_eq!(visible_subjects(&harness), ["Tidy the margins"], "matches a tag name");

    replace_text(&mut harness, "Filter loaded commits", "release/2.0");
    harness.run_steps(3);
    assert_eq!(visible_subjects(&harness), ["Tidy the margins"], "matches a branch name");

    replace_text(&mut harness, "Filter loaded commits", "nothing has this text");
    harness.run_steps(3);
    assert!(visible_subjects(&harness).is_empty(), "text that matches nothing hides every commit");
}

#[test]
fn panel_widths_and_the_whitespace_choice_survive_a_relaunch() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\n  second  \n").unwrap();
    let mut saved = MemoryStorage::default();
    let (sidebar, changes, default_sidebar, default_changes);
    {
        let mut harness = open(path);
        loaded(&mut harness);
        settle(&mut harness);
        default_sidebar = panel_width(&harness, "sidebar");
        default_changes = panel_width(&harness, "changes");

        drag_panel_edge(&mut harness, "sidebar", true, 90.0);
        drag_panel_edge(&mut harness, "changes", false, -90.0);
        sidebar = panel_width(&harness, "sidebar");
        changes = panel_width(&harness, "changes");
        assert!(sidebar > default_sidebar + 40.0, "the sidebar was widened: {default_sidebar} -> {sidebar}");
        assert!(changes > default_changes + 40.0, "the Changes panel was widened: {default_changes} -> {changes}");

        // Hide whitespace is set from the diff's own toolbar.
        harness.get_by_label("notes.txt").click();
        wait(&mut harness, "the diff", diff_loaded);
        settle(&mut harness);
        harness.get_by_role_and_label(Role::CheckBox, "Hide whitespace").click();
        wait(&mut harness, "the whitespace choice", |h| h.state().settings.ignore_whitespace);
        settle(&mut harness);

        // Quitting saves the app state and egui's memory, as eframe does when the window closes.
        eframe::App::save(harness.state_mut(), &mut saved);
        harness.ctx.memory(|memory| eframe::set_value(&mut saved, EGUI_MEMORY_KEY, memory));
    }

    let mut harness = relaunch(path, &saved);
    loaded(&mut harness);
    settle(&mut harness);
    assert!(harness.state().settings.ignore_whitespace, "the whitespace choice is restored");
    assert!((panel_width(&harness, "sidebar") - sidebar).abs() < 2.0, "the sidebar keeps its width after a relaunch");
    assert!((panel_width(&harness, "changes") - changes).abs() < 2.0, "the Changes panel keeps its width after a relaunch");

    // The Settings window shows the restored choice as on.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    wait(&mut harness, "the Settings window", |h| h.query_by_role_and_label(Role::CheckBox, "Hide whitespace-only changes").is_some());
    settle(&mut harness);
    let toggled = harness.get_by_role_and_label(Role::CheckBox, "Hide whitespace-only changes").accesskit_node().toggled();
    assert_eq!(toggled, Some(Toggled::True), "the Settings window shows the whitespace choice as on");
}

#[test]
fn undo_an_amend_restores_the_old_commit_and_keeps_the_change_staged() {
    let repo = repository();
    let path = repo.path();
    let original = git(path, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("forgotten.txt"), "left out\n").unwrap();
    git(path, &["add", "forgotten.txt"]);
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_role_and_label(Role::CheckBox, "Amend last commit").click();
    let amend = format!("{}  Amend last commit", icon::CHECK_CIRCLE);
    wait(&mut harness, "the amend button", |h| h.query_by_role_and_label(Role::Button, &amend).is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::Button, &amend).click();
    idle(&mut harness);
    wait(&mut harness, "the amended commit", |_| git(path, &["ls-tree", "--name-only", "HEAD"]).contains("forgotten.txt"));
    assert_ne!(git(path, &["rev-parse", "HEAD"]), original, "the amend made a new commit");

    toolbar_button(&mut harness, "Undo");
    wait(&mut harness, "the undo confirmation", |h| h.state().dialog.is_some());
    settle(&mut harness);
    harness.get_all_by_label("Undo").last().expect("confirm button").click();
    idle(&mut harness);
    wait(&mut harness, "HEAD back on the original commit", |_| git(path, &["rev-parse", "HEAD"]) == original);
    assert!(!git(path, &["ls-tree", "--name-only", "HEAD"]).contains("forgotten.txt"), "the old commit has no new file");
    assert_eq!(git(path, &["log", "-1", "--format=%s"]), "Add a second line");
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "forgotten.txt", "the change is staged again");
}

#[test]
fn apply_an_identity_profile_from_repository_settings() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);

    repository_menu(&mut harness, &folder_name(path), "Repository settings");
    wait(&mut harness, "the identity form", |h| h.query_by_role_and_label(Role::TextInput, "Name").is_some());
    // The form reads the identity in the background; its name field fills in once it has.
    wait(&mut harness, "the identity to load", |h| {
        h.get_by_role_and_label(Role::TextInput, "Name").accesskit_node().value().as_deref() == Some("Test")
    });
    // The profile is saved from the identity on this tab, through the Profiles tab's button.
    replace_text(&mut harness, "Name", "Riley Park");
    replace_text(&mut harness, "Email", "riley@example.invalid");
    settle(&mut harness);
    harness.get_by_label_contains("Profiles").click();
    settle(&mut harness);
    wait(&mut harness, "the Save as profile button", |h| h.query_by_label_contains("Save as profile").is_some());
    harness.get_by_label_contains("Save as profile").click();
    settle(&mut harness);

    // The identity changes outside NiceGit; the saved profile puts the one shown back.
    git(path, &["config", "user.name", "Someone Else"]);
    git(path, &["config", "user.email", "else@example.invalid"]);
    let apply = format!("{}  Apply", icon::CHECK);
    wait(&mut harness, "the saved profile's Apply button", |h| h.query_by_label(&apply).is_some());
    settle(&mut harness);
    harness.get_by_label(&apply).click();
    idle(&mut harness);
    assert_eq!(git(path, &["config", "user.name"]), "Riley Park");
    assert_eq!(git(path, &["config", "user.email"]), "riley@example.invalid");
}

#[test]
fn search_history_finds_a_commit_older_than_the_loaded_page() {
    let dir = temp_dir();
    let path = dir.path();
    git(path, &["init", "-q", "-b", "main"]);
    // More commits than one page loads. The oldest carries a message no other commit has.
    let total = crate::app::PAGE + 20;
    let mut stream = String::new();
    for index in 1..=total {
        let message = if index == 1 { "The very first note\n".to_string() } else { format!("Commit number {index}\n") };
        stream.push_str(&format!(
            "commit refs/heads/main\ncommitter Test <test@example.invalid> {} +0000\ndata {}\n{message}\n",
            1_000_000_000 + index,
            message.len()
        ));
    }
    let mut import = Command::new("git").args(["fast-import", "--quiet"]).current_dir(path).stdin(Stdio::piped()).spawn().unwrap();
    import.stdin.take().unwrap().write_all(stream.as_bytes()).unwrap();
    assert!(import.wait().unwrap().success());
    let oldest = git(path, &["rev-list", "--max-parents=0", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    let not_loaded =
        harness.state().snapshot().is_some_and(|s| s.commits.len() == crate::app::PAGE && !s.commits.iter().any(|c| c.hash == oldest));
    assert!(not_loaded, "the oldest commit is outside the loaded page");

    harness.get_by_label_contains("Search all history").click();
    wait(&mut harness, "the commit search window", |h| h.state().tools.iter().any(|t| t.title() == "Search commits"));
    settle(&mut harness);
    // The search field takes focus when the window opens.
    harness.event(egui::Event::Text("very first note".into()));
    harness.step();
    harness.key_press(Key::Enter);
    wait(&mut harness, "the search result", |h| shows(h, "The very first note · Test"));
    harness.get_by_label_contains("The very first note · Test").click();
    wait(
        &mut harness,
        "the oldest commit selected",
        |h| matches!(h.state().repo().map(|r| &r.selection), Some(crate::app::Selection::Commit { hash, .. }) if *hash == oldest),
    );
}

#[test]
fn compare_shows_the_detail_of_the_selected_file() {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "readme.txt", "Readme body\n", "Add a readme");
    let mut harness = open(path);
    loaded(&mut harness);

    // Against the first commit, notes.txt changed and readme.txt was added.
    harness.get_by_label("Start the notes").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Compare with working files").click();
    wait(&mut harness, "the changed files", |h| h.query_by_role_and_label(Role::Button, "readme.txt").is_some());
    settle(&mut harness);

    harness.get_by_role_and_label(Role::Button, "readme.txt").click();
    // The detail pane titles the file it shows, and the list's own entry is not that title.
    wait(&mut harness, "the readme.txt detail", |h| {
        h.query_by_role_and_label(Role::Label, "readme.txt").is_some() && h.query_by_label("Loading the change").is_none()
    });
    assert!(harness.query_by_role_and_label(Role::Label, "notes.txt").is_none(), "the previous file's detail is gone");
    assert!(harness.query_by_label("No changes to show").is_none(), "the file's diff has lines to show");
}

#[test]
fn restore_this_version_brings_back_the_files_content_at_that_commit() {
    let repo = repository();
    let path = repo.path();
    // The file changes again after the commit under test, and has unsaved edits on top.
    commit_file(path, "notes.txt", "first\nthird\n", "Rewrite the second line");
    std::fs::write(path.join("notes.txt"), "unsaved edits\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click();
    wait_for_commit_file(&mut harness, "notes.txt");
    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Restore this version").click();
    wait(&mut harness, "the restore confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Restore").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "first\nsecond\n", "the commit's own version is in the file");
    assert_eq!(git(path, &["show", ":notes.txt"]), "first\nsecond", "the index holds the commit's version too");
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "notes.txt", "the restored change is staged");
}

#[test]
fn the_smallest_window_keeps_the_key_controls_on_screen() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    let folder = path.to_path_buf();
    let size = egui::vec2(900.0, 560.0);
    let mut harness = Harness::builder().with_size(size).build_eframe(move |cc| NiceGitApp::new(cc, Some(folder)));
    loaded(&mut harness);
    harness.state_mut().select_working_tree();
    settle(&mut harness);

    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let check = |what: &str, rect: egui::Rect| {
        let inside = rect.min.x >= screen.min.x
            && rect.min.y >= screen.min.y
            && rect.max.x <= screen.max.x
            && rect.max.y <= screen.max.y
            && rect.width() > 0.0
            && rect.height() > 0.0;
        assert!(inside, "{what} lies within the {size:?} window: {rect:?}");
    };

    // Every toolbar button stays on the toolbar at any window size; the last one shows it fits.
    check("the toolbar's first button", harness.get_by_role_and_label(Role::Button, "Undo").rect());
    check("the toolbar's last button", harness.get_by_role_and_label(Role::Button, "Commands").rect());
    check("the commit summary field", harness.get_by_role_and_label(Role::TextInput, "Commit summary").rect());
    check("the first history row", harness.get_by_label("Start the notes").rect());
    check("the newest history row", harness.get_by_label("Add a second line").rect());
}

#[test]
fn command_o_opens_a_repository_chosen_in_the_folder_dialog() {
    let first = repository();
    let second = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);

    crate::file_dialog::answer_next(second.path());
    harness.key_press_modifiers(Modifiers::COMMAND, Key::O);
    wait(&mut harness, "the second repository", |h| h.state().repos.len() == 2);
    loaded(&mut harness);
    let active = harness.state().repo().map(|r| r.path.canonicalize().unwrap());
    assert_eq!(active, Some(second.path().canonicalize().unwrap()), "the chosen repository opens in a new, active tab");
}

#[test]
fn option_command_f_opens_file_content_search() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::F);
    wait(&mut harness, "the content search window", |h| h.state().tools.iter().any(|t| t.id().starts_with("content-search")));
    assert!(harness.query_by_role_and_label(Role::TextInput, "Text in files").is_some());
}

#[test]
fn shift_command_f_opens_history_search() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    wait(&mut harness, "the history search window", |h| h.state().tools.iter().any(|t| t.id() == "commit-search"));
}

#[test]
fn returning_to_the_app_during_an_action_refreshes_once_it_finishes() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.state_mut().settings.auto_refresh = false;
    let focus = |harness: &mut Harness<'static, NiceGitApp>, focused: bool| {
        harness.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
        harness.run_steps(2);
    };

    focus(&mut harness, false);
    harness.state_mut().act("A slow action", |_, _| {
        std::thread::sleep(Duration::from_millis(1500));
        Ok(None)
    });
    let action = harness.state().repo().unwrap().generation;
    focus(&mut harness, true);
    // The return is remembered while the action runs, and no second load starts beside it.
    let start = Instant::now();
    while harness.state().busy.is_some() {
        assert!(harness.state().activation_refresh, "the refresh for returning to the app waits");
        assert_eq!(harness.state().repo().unwrap().generation, action, "no load starts during the action");
        assert!(start.elapsed() < Duration::from_secs(20), "the action finishes");
        harness.step();
        std::thread::sleep(Duration::from_millis(15));
    }
    // Once the action and its own refresh are done, the postponed refresh runs.
    wait(&mut harness, "the postponed refresh", |h| {
        !h.state().activation_refresh && h.state().repo().is_some_and(|r| r.generation > action)
    });
}

#[test]
fn open_a_repository_from_the_repository_menu_and_the_empty_window() {
    let first = repository();
    let second = repository();
    let third = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);

    crate::file_dialog::answer_next(second.path());
    repository_menu(&mut harness, &folder_name(first.path()), "Open repository");
    wait(&mut harness, "the second repository", |h| h.state().repos.len() == 2);
    loaded(&mut harness);
    assert_eq!(harness.state().repo().map(|r| r.path.canonicalize().unwrap()), Some(second.path().canonicalize().unwrap()));

    // With nothing open, the empty window offers the same choice.
    let mut empty = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).build_eframe(|cc| NiceGitApp::new(cc, None));
    settle(&mut empty);
    crate::file_dialog::answer_next(third.path());
    empty.get_by_label(&format!("{}  Open repository…", icon::FOLDER_OPEN)).click();
    wait(&mut empty, "the chosen repository", |h| h.state().snapshot().is_some() && h.state().busy.is_none());
    assert_eq!(empty.state().repo().map(|r| r.path.canonicalize().unwrap()), Some(third.path().canonicalize().unwrap()));
}

#[test]
fn fetch_and_refresh_from_the_toolbar() {
    let repo = repository();
    let path = repo.path();
    let remote = temp_dir();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(path, &["remote", "add", "origin", &remote.path().to_string_lossy()]);
    git(path, &["push", "-q", "-u", "origin", "main"]);
    let other = temp_dir();
    let clone = other.path().join("clone");
    git(other.path(), &["clone", "-q", &remote.path().to_string_lossy(), "clone"]);
    git(&clone, &["config", "user.name", "Other"]);
    git(&clone, &["config", "user.email", "other@example.invalid"]);
    std::fs::write(clone.join("theirs.txt"), "theirs\n").unwrap();
    git(&clone, &["add", "theirs.txt"]);
    git(&clone, &["commit", "-qm", "Work from elsewhere"]);
    git(&clone, &["push", "-q", "origin", "main"]);
    let theirs = git(&clone, &["rev-parse", "HEAD"]);
    let mut harness = open(path);
    loaded(&mut harness);
    harness.state_mut().settings.auto_refresh = false;

    toolbar_button(&mut harness, "Fetch");
    idle(&mut harness);
    wait(&mut harness, "the fetched commit", |_| git(path, &["rev-parse", "origin/main"]) == theirs);
    wait(&mut harness, "one commit to pull", |h| h.state().snapshot().and_then(|s| s.behind) == Some(1));

    // A change made outside, with automatic refresh off, appears after Refresh.
    std::fs::write(path.join("outside.txt"), "outside\n").unwrap();
    toolbar_button(&mut harness, "Refresh");
    idle(&mut harness);
    wait(&mut harness, "the refreshed changes", |h| {
        h.state().snapshot().is_some_and(|s| s.status.iter().any(|entry| entry.path == "outside.txt"))
    });
}

#[test]
fn outside_changes_wait_while_a_review_window_is_open() {
    // As in the Mac app's sheets, these windows hold refreshes while they are open.
    for (item, id) in [("Stashes", "stashes"), ("Repository settings", "repository-settings")] {
        let repo = repository();
        let path = repo.path();
        let mut harness = open(path);
        loaded(&mut harness);
        let listed =
            |h: &Harness<'static, NiceGitApp>| h.state().snapshot().is_some_and(|s| s.status.iter().any(|e| e.path == "outside.txt"));

        repository_menu(&mut harness, &folder_name(path), item);
        wait(&mut harness, item, |h| h.state().tools.iter().any(|t| t.id() == id));
        std::thread::sleep(Duration::from_millis(600));
        std::fs::write(path.join("outside.txt"), "made in another app\n").unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1500) {
            harness.step();
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(!listed(&harness), "nothing refreshes under the {item} window");

        harness.state_mut().tools.clear();
        wait(&mut harness, "the refresh once it closes", listed);
    }
}

#[test]
fn settings_say_when_side_by_side_is_not_in_effect() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("notes.txt").click();
    wait(&mut harness, "the diff panel", |h| h.state().diff_panel_width.is_some());
    harness.state_mut().settings.split_diff = true;
    harness.state_mut().show_settings = true;
    let narrow = harness.state().diff_panel_width.is_some_and(|width| !crate::diff_view::split_fits(width));

    // At the default window the panel is too narrow for two columns, and Settings says so.
    wait(&mut harness, "the settings note", |h| h.query_all_by_label_contains("Not in effect now").next().is_some() == narrow);
    harness.state_mut().settings.split_diff = false;
    wait(&mut harness, "the plain note", |h| h.query_all_by_label_contains("Needs a diff panel at least").next().is_some());
}

/// Drags the history column edge with this accessible name by `dx` points.
fn drag_column_edge(harness: &mut App, name: &str, dx: f32) {
    let edge = harness.get_by_label(name).rect().center();
    let press = |down: bool, pos: egui::Pos2| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    };
    harness.hover_at(edge);
    harness.step();
    harness.event(press(true, edge));
    harness.step();
    for step in 1..=10 {
        harness.event(egui::Event::PointerMoved(edge + egui::vec2(dx * step as f32 / 10.0, 0.0)));
        harness.step();
    }
    harness.event(press(false, edge + egui::vec2(dx, 0.0)));
    settle(harness);
}

#[test]
fn history_columns_resize_by_dragging_their_header_edges() {
    use crate::ui::history_columns::Column;
    let repo = repository();
    let mut harness = open(repo.path());
    // Without the repositories column, the history has room to widen its columns.
    harness.state_mut().settings.show_repositories = false;
    loaded(&mut harness);
    let width = |h: &App, column| h.state().settings.history_columns.width(column, 0.0);
    let refs = width(&harness, Column::Refs);
    let id = width(&harness, Column::Id);
    let message = harness.get_by_label("Add a second line").rect();

    // Branch / tag widens from its right edge, pushing the message right.
    drag_column_edge(&mut harness, "Resize the Branch / tag column", 60.0);
    assert!((width(&harness, Column::Refs) - (refs + 60.0)).abs() < 2.0, "{}", width(&harness, Column::Refs));
    // The commit's ID widens from its left edge, toward the message.
    drag_column_edge(&mut harness, "Resize the Commit column", -40.0);
    assert!((width(&harness, Column::Id) - (id + 40.0)).abs() < 2.0, "{}", width(&harness, Column::Id));
    // Rows follow the header: the row is unchanged, but its columns moved.
    assert_eq!(harness.get_by_label("Add a second line").rect(), message, "a row spans the history whatever its columns");

    // Dragging far stops before the message is squeezed under its minimum, leaving out the
    // columns after it; narrowing again brings them back.
    drag_column_edge(&mut harness, "Resize the Branch / tag column", 1000.0);
    let header = harness.get_by_label("History columns").rect();
    let graph = harness.get_by_label("Resize the Graph column").rect().center().x
        - harness.get_by_label("Resize the Branch / tag column").rect().center().x;
    let layout = harness.state().settings.history_columns.layout(header.left(), header.right(), graph);
    assert!(layout.message().span() >= crate::ui::history_columns::MIN_MESSAGE - 1.0, "{:?}", layout.message());
    assert!(harness.query_by_label("Resize the Commit column").is_none(), "the ID makes room");
    drag_column_edge(&mut harness, "Resize the Branch / tag column", -1000.0);
    assert!(harness.query_by_label("Resize the Commit column").is_some(), "the ID returns");

    // The header's menu restores every column's width.
    harness.get_by_label("History columns").click_secondary();
    wait(&mut harness, "the columns menu", |h| h.query_by_label("Restore column widths").is_some());
    harness.get_by_label("Restore column widths").click();
    settle(&mut harness);
    assert!(harness.state().settings.history_columns.widths.is_empty());
    assert_eq!(width(&harness, Column::Refs), refs);
}

#[test]
fn right_clicking_the_history_header_chooses_its_columns() {
    use crate::ui::history_columns::Column;
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    let header = |h: &mut App| {
        h.get_by_label("History columns").click_secondary();
        wait(h, "the columns menu", |h| h.query_by_role_and_label(Role::CheckBox, "Graph").is_some());
    };

    header(&mut harness);
    let checked = |h: &App, name: &str| h.get_by_role_and_label(Role::CheckBox, name).accesskit_node().toggled();
    assert_eq!(checked(&harness, "Graph"), Some(Toggled::True));
    assert!(harness.get_by_role_and_label(Role::CheckBox, "Commit message").accesskit_node().is_disabled(), "the message stays");
    harness.get_by_role_and_label(Role::CheckBox, "Graph").click();
    settle(&mut harness);
    assert!(!harness.state().settings.history_columns.shown(Column::Graph));
    assert!(harness.query_by_label("Resize the Graph column").is_none(), "a hidden column has no edge to drag");

    // Ticking it again brings it back.
    if harness.query_by_role_and_label(Role::CheckBox, "Graph").is_none() {
        header(&mut harness);
    }
    assert_eq!(checked(&harness, "Graph"), Some(Toggled::False));
    harness.get_by_role_and_label(Role::CheckBox, "Graph").click();
    settle(&mut harness);
    assert!(harness.state().settings.history_columns.shown(Column::Graph));
    assert!(harness.query_by_label("Resize the Graph column").is_some());
}

/// Writes an unstaged file into the repository, creating its folders.
fn write_changed_file(dir: &Path, file: &str) {
    let full = dir.join(file);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, "changed\n").unwrap();
}

/// The text in the Changes panel's filter field, as the app holds it.
fn change_filter(harness: &App) -> String {
    harness.state().repo().map(|r| r.change_filter.clone()).unwrap_or_default()
}

#[test]
fn filter_narrows_the_changed_files() {
    let repo = repository();
    let path = repo.path();
    for file in ["alpha-report.txt", "beta-notes.md", "gamma.rs", "delta.rs", "epsilon.txt", "zeta-report.md", "eta.txt", "theta.md"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (8)"));

    type_into(&mut harness, "Filter changed files", "REPORT");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (2 of 8)"));
    assert!(harness.query_by_label("alpha-report.txt").is_some(), "a match shows");
    assert!(harness.query_by_label("zeta-report.md").is_some(), "every match shows");
    assert!(harness.query_by_label("beta-notes.md").is_none(), "other files are hidden");
    assert!(harness.query_by_label("gamma.rs").is_none(), "other files are hidden");
}

#[test]
fn filter_hides_folders_without_matches_in_tree_view() {
    let repo = repository();
    let path = repo.path();
    for file in ["alpha/one.txt", "alpha/two.txt", "beta/three.txt", "beta/four.txt", "root.txt", "extra.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (6)"));
    harness.get_by_label("Tree").click();
    settle(&mut harness);
    wait(&mut harness, "the folder tree", |h| shows(h, "alpha") && shows(h, "beta"));

    type_into(&mut harness, "Filter changed files", "three");
    wait(&mut harness, "the filtered tree", |h| shows(h, "Unstaged files (1 of 6)"));
    assert!(harness.query_by_label("three.txt").is_some(), "the match shows");
    assert!(shows(&harness, "beta"), "the folder with the match shows, expanded");
    assert!(!shows(&harness, "alpha"), "a folder with no matches is hidden");

    // Escape clears the filter, and the folder that had no match comes back.
    harness.key_press(Key::Escape);
    wait(&mut harness, "the filter to clear", |h| change_filter(h).is_empty());
    wait(&mut harness, "the full tree", |h| shows(h, "alpha") && shows(h, "Unstaged files (6)"));
}

#[test]
fn stage_all_with_a_filter_still_stages_everything() {
    let repo = repository();
    let path = repo.path();
    for file in ["apple.txt", "banana.txt", "cherry.txt", "date.txt", "elder.txt", "fig.txt", "grape.txt", "honeydew.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (8)"));

    type_into(&mut harness, "Filter changed files", "apple");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (1 of 8)"));
    harness.get_by_label("Stage All Changes").hover();
    wait(&mut harness, "the hover text", |h| shows(h, "including those hidden by the filter"));

    harness.get_by_label("Stage All Changes").click();
    idle(&mut harness);
    wait(&mut harness, "every file to be staged", |_| git(path, &["diff", "--cached", "--name-only"]).lines().count() == 8);
    assert!(git(path, &["diff", "--name-only"]).is_empty(), "nothing is left unstaged");
}

/// Commits `src/a.txt` and `docs/x.md`, then changes both and adds an untracked `src/new.txt`.
fn changed_folders(dir: &Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("src/a.txt"), "a\n").unwrap();
    std::fs::write(dir.join("docs/x.md"), "x\n").unwrap();
    git(dir, &["add", "--", "src/a.txt", "docs/x.md"]);
    git(dir, &["commit", "-q", "-m", "Add the folders"]);
    std::fs::write(dir.join("src/a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("docs/x.md"), "changed\n").unwrap();
    std::fs::write(dir.join("src/new.txt"), "new\n").unwrap();
}

/// The label of a folder's header in the tree view.
fn folder_header(name: &str) -> String {
    format!("{}  {name}", icon::FOLDER)
}

#[test]
fn folder_menu_stages_and_unstages_every_file_in_the_folder() {
    let repo = repository();
    let path = repo.path();
    changed_folders(path);
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (3)"));
    harness.get_by_label("Tree").click();
    settle(&mut harness);
    wait(&mut harness, "the folder tree", |h| h.query_by_label(&folder_header("src")).is_some());

    harness.get_by_label(&folder_header("src")).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Stage folder").click();
    idle(&mut harness);
    assert_eq!(git(path, &["diff", "--cached", "--name-only"]), "src/a.txt\nsrc/new.txt", "both files in the folder are staged");
    assert_eq!(git(path, &["diff", "--name-only"]), "docs/x.md", "the other folder is not staged");
    assert!(shows(&harness, "Staged files (2)"), "the staged list counts the folder's files");

    wait(&mut harness, "the staged folder", |h| h.query_by_label(&folder_header("src")).is_some());
    harness.get_by_label(&folder_header("src")).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Unstage folder").click();
    idle(&mut harness);
    assert!(git(path, &["diff", "--cached", "--name-only"]).is_empty(), "nothing is staged");
    assert!(path.join("src/new.txt").exists(), "the untracked file is kept");
    assert!(shows(&harness, "Unstaged files (3)"), "every file is unstaged again");
}

#[test]
fn folder_menu_discards_only_its_folder() {
    let repo = repository();
    let path = repo.path();
    changed_folders(path);
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (3)"));
    harness.get_by_label("Tree").click();
    settle(&mut harness);
    wait(&mut harness, "the folder tree", |h| h.query_by_label(&folder_header("src")).is_some());

    harness.get_by_label(&folder_header("src")).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Discard folder changes").click();
    wait(&mut harness, "the discard confirmation", |h| h.state().dialog.is_some());
    assert!(shows(&harness, "Discard changes in src?"), "the title names the folder");
    assert!(shows(&harness, "Staged and unstaged changes to 2 file(s) are lost"), "the text counts the folder's files");
    harness.get_by_label("Discard").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(path.join("src/a.txt")).unwrap(), "a\n", "the modified file is restored");
    assert!(!path.join("src/new.txt").exists(), "the untracked file is deleted");
    assert_eq!(std::fs::read_to_string(path.join("docs/x.md")).unwrap(), "changed\n", "the other folder keeps its change");
    assert_eq!(git(path, &["diff", "--name-only"]), "docs/x.md");
    assert!(shows(&harness, "Unstaged files (1)"));
}

#[test]
fn folder_menu_under_a_filter_acts_only_on_the_shown_files() {
    let repo = repository();
    let path = repo.path();
    changed_folders(path);
    // The filter field appears only with more than five changes, so three more join the others.
    for file in ["other/one.txt", "other/two.txt", "other/three.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (6)"));
    harness.get_by_label("Tree").click();
    settle(&mut harness);
    type_into(&mut harness, "Filter changed files", "a.txt");
    wait(&mut harness, "the filtered tree", |h| shows(h, "Unstaged files (1 of 6)"));

    harness.get_by_label(&folder_header("src")).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Discard folder changes").click();
    wait(&mut harness, "the discard confirmation", |h| h.state().dialog.is_some());
    assert!(shows(&harness, "Staged and unstaged changes to 1 file(s) are lost"), "only the shown file is counted");
    assert!(shows(&harness, "Only files shown by the filter are included"), "the confirmation says so");
    harness.get_by_label("Discard").click();
    idle(&mut harness);
    assert_eq!(std::fs::read_to_string(path.join("src/a.txt")).unwrap(), "a\n");
    assert!(path.join("src/new.txt").exists(), "a file hidden by the filter is left alone");
    assert_eq!(git(path, &["diff", "--name-only"]), "docs/x.md", "the other folder keeps its change");
}

#[test]
fn folder_menu_copies_the_folder_path_with_a_trailing_slash() {
    let repo = repository();
    let path = repo.path();
    changed_folders(path);
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (3)"));
    harness.get_by_label("Tree").click();
    settle(&mut harness);
    wait(&mut harness, "the folder tree", |h| h.query_by_label(&folder_header("docs")).is_some());

    harness.get_by_label(&folder_header("docs")).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Copy folder path").click();
    let mut copied = None;
    let start = Instant::now();
    while copied.is_none() && start.elapsed() < Duration::from_secs(10) {
        harness.step();
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
    }
    assert_eq!(copied.as_deref(), Some("docs/"), "the folder's path is copied with a trailing slash");
}

#[test]
fn filter_field_hidden_with_few_changes() {
    let repo = repository();
    let path = repo.path();
    write_changed_file(path, "alpha.txt");
    write_changed_file(path, "beta.txt");
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (2)"));
    assert!(harness.query_by_label("Filter changed files").is_none(), "two changes need no filter");
}

#[test]
fn filter_escape_clears_the_filter_and_keeps_the_open_diff() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    for file in ["one.txt", "two.txt", "three.txt", "four.txt", "five.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (6)"));
    harness.get_by_label("notes.txt").click();
    wait(
        &mut harness,
        "the diff of notes.txt",
        |h| matches!(h.state().repo().map(|r| &r.selection), Some(crate::app::Selection::Change { entry, .. }) if entry.path == "notes.txt"),
    );

    type_into(&mut harness, "Filter changed files", "notes");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (1 of 6)"));
    harness.key_press(Key::Escape);
    wait(&mut harness, "the filter to clear", |h| change_filter(h).is_empty());
    assert!(shows(&harness, "Unstaged files (6)"), "every file is listed again");
    assert!(
        matches!(harness.state().repo().map(|r| &r.selection), Some(crate::app::Selection::Change { entry, .. }) if entry.path == "notes.txt"),
        "Escape in the filter leaves the open diff alone"
    );
}

#[test]
fn escape_after_selecting_a_commit_clears_the_selection_not_the_filter() {
    let repo = repository();
    let path = repo.path();
    for file in ["one.txt", "two.txt", "three.txt", "four.txt", "five.txt", "six.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Filter changed files", "two");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (1 of 6)"));

    // Selecting a commit shows the inspector in place of the Changes panel, so the field loses focus.
    // The commit's row is the button named by its subject; the accessibility tree also has a node
    // that carries the row's short ID with the subject.
    harness.get_by_role_and_label(Role::Button, "Add a second line").click();
    wait(&mut harness, "the commit to be selected", |h| {
        matches!(h.state().repo().map(|r| &r.selection), Some(crate::app::Selection::Commit { .. }))
    });
    harness.key_press(Key::Escape);
    wait(&mut harness, "the selection to clear", |h| {
        !matches!(h.state().repo().map(|r| &r.selection), Some(crate::app::Selection::Commit { .. }))
    });
    assert_eq!(change_filter(&harness), "two", "the filter keeps its text");
}

#[test]
fn filter_shortcut_focuses_the_filter_field() {
    let repo = repository();
    let path = repo.path();
    for file in ["one.txt", "two.txt", "three.txt", "four.txt", "five.txt", "six.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    wait(&mut harness, "the changed files", |h| shows(h, "Unstaged files (6)"));

    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::L);
    harness.step();
    harness.event(egui::Event::Text("two".into()));
    wait(&mut harness, "the typing to reach the filter", |h| change_filter(h) == "two");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (1 of 6)"));
}

#[test]
fn filter_clears_when_the_branch_changes() {
    let repo = repository();
    let path = repo.path();
    for file in ["one.txt", "two.txt", "three.txt", "four.txt", "five.txt", "six.txt"] {
        write_changed_file(path, file);
    }
    let mut harness = open(path);
    loaded(&mut harness);
    type_into(&mut harness, "Filter changed files", "two");
    wait(&mut harness, "the filtered list", |h| shows(h, "Unstaged files (1 of 6)"));

    git(path, &["switch", "-q", "-c", "other"]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::R);
    wait(&mut harness, "the new branch to clear the filter", |h| change_filter(h).is_empty());
    assert!(shows(&harness, "Unstaged files (6)"), "the other branch lists every file");
}

#[test]
fn a_notice_opens_its_link_only_when_its_open_button_is_clicked() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow_mut().clear());

    let url = "https://example.com/pull/1";
    harness.state_mut().notice = Some(crate::app::Notice {
        text: "Created pull request #1.".into(),
        is_error: false,
        action: Some(crate::app::NoticeAction::OpenUrl(url.into())),
        detail: None,
    });
    wait(&mut harness, "the notice's Open button", |h| h.query_by_label("Open").is_some());
    settle(&mut harness);
    let opened = crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow().clone());
    assert!(opened.is_empty(), "the link does not open before the button is clicked");

    harness.get_by_label("Open").click();
    settle(&mut harness);
    let opened = crate::ui::changes::OPENED_URLS.with(|opened| opened.borrow().clone());
    assert_eq!(opened, vec![url.to_string()]);
    assert!(harness.state().notice.is_none(), "opening the link dismisses the notice");
}

#[test]
fn branch_tracking_is_read_again_only_when_a_tip_moved() {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    // A topic branch tracking its remote copy, which is then committed to. Main stays checked out.
    git(path, &["checkout", "-q", "-b", "topic"]);
    git(path, &["push", "-q", "-u", "origin", "topic"]);
    git(path, &["checkout", "-q", "main"]);
    let mut harness = open(path);
    loaded(&mut harness);
    idle(&mut harness);
    // The first read has arrived once the sidebar has drawn the branches.
    wait(&mut harness, "the first tracking read", |h| {
        h.state().repo().is_some_and(|r| r.branch_tracking.as_ref().and_then(|task| task.peek()).is_some())
    });
    let reads = |h: &App| h.state().repo().map_or(0, |r| r.branch_tracking_reads);
    let first = reads(&harness);

    // Nothing moved, so refreshing does not count the branches again.
    harness.state_mut().load(false);
    idle(&mut harness);
    harness.state_mut().load(false);
    idle(&mut harness);
    assert_eq!(reads(&harness), first, "refreshes without a moved tip do not start a tracking read");

    // A commit on topic moves its tip, so the next refresh reads the counts again.
    git(path, &["checkout", "-q", "topic"]);
    commit_file(path, "topic.txt", "Topic work\n", "Work on the topic");
    git(path, &["checkout", "-q", "main"]);
    harness.state_mut().load(false);
    idle(&mut harness);
    wait(&mut harness, "the topic branch to show one commit to push", |h| shows(h, "\u{2191}1 \u{2193}0"));
    assert_eq!(reads(&harness), first + 1, "the moved tip starts exactly one tracking read");
}

/// Lets the watcher's events from the last load pass, and any refresh they start, so the load
/// counts that a test compares afterwards are its own.
fn settle_after_load(harness: &mut App) {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(40));
        harness.step();
    }
    wait(harness, "any refresh from the load to finish", |h| h.state().repo().is_some_and(|r| !r.loading));
}

/// The quick status refreshes and the full loads that the app has started so far.
fn load_counts(harness: &App) -> (usize, usize) {
    (harness.state().quick_loads, harness.state().full_loads)
}

#[test]
fn a_saved_working_file_refreshes_only_the_status() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    settle_after_load(&mut harness);
    let (quick, full) = load_counts(&harness);

    std::fs::write(path.join("saved-elsewhere.txt"), "saved in another app\n").unwrap();
    wait(&mut harness, "the new file in the Changes panel", |h| shows(h, "saved-elsewhere.txt"));
    let (quick_after, full_after) = load_counts(&harness);
    assert!(quick_after > quick, "the file change starts a quick status refresh");
    assert_eq!(full_after, full, "no full load: no branch, commit, or Git file changed");
}

#[test]
fn a_commit_made_outside_reloads_the_whole_history() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    settle_after_load(&mut harness);
    let (quick, full) = load_counts(&harness);

    commit_file(path, "outside.txt", "made in another app\n", "Commit from another app");
    wait(&mut harness, "the commit in the history", |h| {
        h.state().snapshot().is_some_and(|s| s.commits.iter().any(|c| c.subject == "Commit from another app"))
    });
    let (quick_after, full_after) = load_counts(&harness);
    assert_eq!(quick_after, quick, "the commit moved HEAD and the refs, so no quick refresh");
    assert!(full_after > full, "the commit's Git files start a full load");
}

#[test]
fn returning_to_the_app_reloads_everything() {
    let repo = repository();
    let path = repo.path();
    let mut harness = open(path);
    loaded(&mut harness);
    settle_after_load(&mut harness);
    let (quick, full) = load_counts(&harness);
    let focus = |harness: &mut App, focused: bool| {
        harness.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
        harness.run_steps(3);
    };

    focus(&mut harness, false);
    focus(&mut harness, true);
    wait(&mut harness, "the full refresh on return", |h| load_counts(h).1 > full);
    assert_eq!(load_counts(&harness).0, quick, "returning to the app never starts a quick refresh");
}

#[test]
fn rust_changes_are_coloured_and_the_setting_is_on_by_default() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("lib.rs"), "fn main() {\n    let text = \"hi\";\n}\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    harness.get_by_label("lib.rs").click();
    wait(&mut harness, "the diff of lib.rs", |h| h.state().diff_panel_width.is_some() && h.state().repos[h.state().active].diff.is_some());
    let coloured = harness.state().repos[harness.state().active].diff.as_ref().map(|diff| diff.coloured_hunks());
    assert_eq!(coloured, Some(1), "the Rust file's change is coloured by its language");

    // Settings lists the choice, on by default.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    wait(&mut harness, "the Settings window", |h| h.query_by_role_and_label(Role::CheckBox, "Syntax highlighting").is_some());
    let toggled = harness.get_by_role_and_label(Role::CheckBox, "Syntax highlighting").accesskit_node().toggled();
    assert_eq!(toggled, Some(Toggled::True), "syntax highlighting is on by default");
}
