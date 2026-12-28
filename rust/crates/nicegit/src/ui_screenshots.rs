//! Renders the app offscreen to PNG files for design review, without needing a display. Run with
//! `NICEGIT_SCREENSHOTS=<folder> cargo test -p nicegit screenshots -- --ignored`, optionally with
//! `NICEGIT_SCREENSHOT_REPO=<repository>`; otherwise a small repository is made for the run.

use std::path::{Path, PathBuf};

use egui::accesskit::Role;
use egui_kittest::kittest::{By, Queryable};
use egui_kittest::Harness;
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::theme::Appearance;
use crate::ui_tests::*;
use crate::ui_tests_more::{publish_to_bare, wait_for_stageable_lines};

type App = Harness<'static, NiceGitApp>;

fn open_rendering(path: &Path, appearance: Appearance) -> App {
    open_rendering_at(path, appearance, egui::vec2(1440.0, 900.0))
}

fn open_rendering_at(path: &Path, appearance: Appearance, size: egui::Vec2) -> App {
    let path: PathBuf = path.to_path_buf();
    let mut harness = Harness::builder().with_size(size).wgpu().build_eframe(move |cc| NiceGitApp::new(cc, Some(path)));
    harness.state_mut().settings.appearance = appearance;
    loaded(&mut harness);
    harness
}

fn save(harness: &mut App, folder: &Path, name: &str) {
    harness.run_steps(4);
    let image = harness.render().expect("render the frame");
    image.save(folder.join(format!("{name}.png"))).expect("save the image");
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn screenshots() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let made = repository();
    let path = std::env::var_os("NICEGIT_SCREENSHOT_REPO").map(PathBuf::from).unwrap_or_else(|| {
        let long = format!("first\nsecond, now with a much longer line that {}\n", "keeps going ".repeat(16));
        std::fs::write(made.path().join("notes.txt"), long).unwrap();
        made.path().to_path_buf()
    });
    let changed = git(&path, &["diff", "--name-only"]);
    let file = changed.lines().next().unwrap_or("notes.txt").to_string();

    for (theme, appearance) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        let mut harness = open_rendering(&path, appearance);
        save(&mut harness, &folder, &format!("main-{theme}"));

        // Commits waiting to be pulled, counted on the Fetch button.
        let active = harness.state().active;
        let behind = harness.state().repos[active].snapshot.as_ref().and_then(|s| s.behind);
        harness.state_mut().repos[active].snapshot.as_mut().map(std::sync::Arc::make_mut).unwrap().behind = Some(3);
        save(&mut harness, &folder, &format!("toolbar-badge-{theme}"));
        harness.state_mut().repos[active].snapshot.as_mut().map(std::sync::Arc::make_mut).unwrap().behind = behind;

        // The menu that chooses what the Fetch and Pull button does.
        harness.get_by_label("Fetch and Pull options").click();
        wait(&mut harness, "the Fetch and Pull menu", |h| h.query_by_role_and_label(Role::RadioButton, "Pull").is_some());
        save(&mut harness, &folder, &format!("sync-menu-{theme}"));
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);

        // A changed file's diff. Side by side is rendered below from a wider window, since this
        // diff panel is narrower than it needs and would show the same single column.
        harness.get_all_by_label(&file).next().expect("a changed file").click();
        wait(&mut harness, "the diff", |h| h.state().repo().is_some_and(|r| r.diff.is_some() && !r.diff_loading));
        save(&mut harness, &folder, &format!("diff-unified-{theme}"));

        // A change's own buttons, shown while the pointer is over it.
        wait(&mut harness, "stageable lines", |h| h.state().repo().is_some_and(|r| r.diff_options.selectable));
        let field = harness.get_by_label("Find in diff").rect();
        for step in 0..120 {
            harness.hover_at(egui::pos2(field.center().x + 120.0, field.bottom() + 8.0 + step as f32 * 5.0));
            harness.run_steps(2);
            if harness.query_by_label("Stage this change").is_some() {
                break;
            }
        }
        save(&mut harness, &folder, &format!("diff-change-buttons-{theme}"));

        // The built-in editor on the same file.
        let edit = format!("{}  Edit", icon::PENCIL_SIMPLE);
        if harness.query_by_label(&edit).is_some() {
            harness.get_by_label(&edit).click_accesskit();
            wait(&mut harness, "the editor", |h| h.query_by_role_and_label(Role::TextInput, "File contents").is_some());
            save(&mut harness, &folder, &format!("editor-{theme}"));
            harness.state_mut().tools.clear();
        }

        // Settings over the main window.
        harness.state_mut().show_settings = true;
        save(&mut harness, &folder, &format!("settings-{theme}"));
        harness.state_mut().show_settings = false;

        // Something dragged over the window.
        harness.input_mut().hovered_files.push(egui::HoveredFile::default());
        save(&mut harness, &folder, &format!("drop-target-{theme}"));
        harness.input_mut().hovered_files.clear();

        // The interface at 130%, as someone who has made everything larger sees it.
        harness.ctx.set_zoom_factor(1.3);
        harness.run_steps(3);
        save(&mut harness, &folder, &format!("large-{theme}"));
        harness.ctx.set_zoom_factor(1.0);
        harness.run_steps(3);

        // The keyboard shortcuts.
        harness.state_mut().show_shortcuts = true;
        save(&mut harness, &folder, &format!("shortcuts-{theme}"));
        harness.state_mut().show_shortcuts = false;

        // Side by side needs a diff panel at least 560 points wide, which a 1440-point window
        // with both sidebars open does not leave; a wider window shows it in effect.
        let mut wide = open_rendering_at(&path, appearance, egui::vec2(1920.0, 1080.0));
        wide.state_mut().settings.split_diff = true;
        wide.get_all_by_label(&file).next().expect("a changed file").click();
        wait(&mut wide, "the diff", |h| h.state().repo().is_some_and(|r| r.diff.is_some() && !r.diff_loading));
        save(&mut wide, &folder, &format!("diff-split-wide-{theme}"));

        // The history at full width, with every column, and its header's menu of columns.
        wide.state_mut().close_diff();
        wait(&mut wide, "the history", |h| h.query_by_label("History columns").is_some());
        save(&mut wide, &folder, &format!("history-wide-{theme}"));
        // A commit's inspector, with each file's line counts.
        let head = wide.state().snapshot().and_then(|s| s.head_hash.clone()).expect("a commit");
        wide.state_mut().select_commit(head);
        wait(&mut wide, "the commit's files", |h| h.state().repo().is_some_and(|r| !r.commit_files.is_empty()));
        save(&mut wide, &folder, &format!("inspector-{theme}"));
        wide.state_mut().clear_selection();
        let active = wide.state().active;
        let behind = wide.state().repos[active].snapshot.as_ref().and_then(|s| s.behind);
        wide.state_mut().repos[active].snapshot.as_mut().map(std::sync::Arc::make_mut).unwrap().behind = Some(3);
        save(&mut wide, &folder, &format!("toolbar-badge-wide-{theme}"));
        wide.state_mut().repos[active].snapshot.as_mut().map(std::sync::Arc::make_mut).unwrap().behind = behind;
        wide.get_by_label("History columns").click_secondary();
        wait(&mut wide, "the columns menu", |h| h.query_by_label("Restore column widths").is_some());
        save(&mut wide, &folder, &format!("history-columns-menu-{theme}"));
    }
}

// MARK: Design review of new interface pieces

fn review_folder() -> Option<PathBuf> {
    let folder = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from)?;
    std::fs::create_dir_all(&folder).unwrap();
    Some(folder)
}

fn commit_file(dir: &Path, file: &str, contents: &str, message: &str) {
    std::fs::write(dir.join(file), contents).unwrap();
    git(dir, &["add", "--", file]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn commit_as(dir: &Path, name: &str, email: &str, message: &str) {
    let (name, email) = (format!("user.name={name}"), format!("user.email={email}"));
    git(dir, &["-c", &name, "-c", &email, "commit", "-q", "--allow-empty", "-m", message]);
}

fn shows_text(harness: &App, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

/// Replaces the text in the sidebar's filter field.
fn filter_references(harness: &mut App, text: &str) {
    harness.get_by_role_and_label(Role::TextInput, "Filter references").focus();
    harness.step();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.step();
    harness.get_by_role_and_label(Role::TextInput, "Filter references").type_text(text);
    harness.run_steps(3);
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn review_screenshots() {
    let Some(folder) = review_folder() else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    diff_context_shots(&folder);
    history_scope_shots(&folder);
    changes_panel_shots(&folder);
    trailers_shots(&folder);
    commit_template_shots(&folder);
    stash_inspector_shots(&folder);
    rebase_and_reword_shots(&folder);
    commit_menu_shots(&folder);
    remote_branch_menu_shots(&folder);
    new_tag_shots(&folder);
    force_push_shots(&folder);
    settings_shots(&folder);
}

fn diff_context_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let body: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    std::fs::write(path.join("long.txt"), &body).unwrap();
    git(path, &["add", "long.txt"]);
    git(path, &["commit", "-q", "-m", "Add a long file"]);
    std::fs::write(path.join("long.txt"), body.replace("line 20\n", "twenty\n")).unwrap();
    for width in [1440.0, 1100.0] {
        let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(width, 900.0));
        harness.get_all_by_label("long.txt").next().expect("the changed file").click();
        wait_for_stageable_lines(&mut harness);
        save(&mut harness, folder, &format!("diff-header-{width}-dark"));
        harness.get_by_role_and_label(Role::ComboBox, "Context lines").click();
        settle(&mut harness);
        save(&mut harness, folder, &format!("diff-context-menu-{width}-dark"));
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);
    }
}

fn history_scope_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    git(path, &["checkout", "-q", "feature"]);
    commit_file(path, "feature.txt", "feature\n", "Feature only work");
    git(path, &["checkout", "-q", "main"]);
    for width in [1440.0, 1100.0] {
        let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(width, 900.0));
        wait(&mut harness, "the feature commit in the graph", |h| h.query_by_label("Feature only work").is_some());
        harness.get_by_role_and_label(Role::ComboBox, "Branches shown").click();
        settle(&mut harness);
        save(&mut harness, folder, &format!("history-branches-menu-{width}-dark"));
        harness.get_by_label("Local branches").click();
        wait(&mut harness, "the local branches note", |h| shows_text(h, "Showing local branches."));
        save(&mut harness, folder, &format!("history-branches-local-{width}-dark"));
    }
}

fn changes_panel_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    for n in 0..8 {
        std::fs::write(path.join(format!("file{n:02}.txt")), "x\n").unwrap();
    }
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    git(path, &["add", "--", "file00.txt", "file01.txt", "file02.txt"]);
    for (appearance, theme) in [(Appearance::Dark, "dark"), (Appearance::Light, "light")] {
        let mut harness = open_rendering_at(path, appearance, egui::vec2(1440.0, 900.0));
        wait(&mut harness, "the staged files", |h| shows_text(h, "Staged files (3)"));
        save(&mut harness, folder, &format!("changes-panel-{theme}"));
        if theme == "dark" {
            harness.get_by_label("Filter changed files").click();
            harness.step();
            harness.event(egui::Event::Text("file0".into()));
            wait(&mut harness, "the filtered headers", |h| shows_text(h, "Unstaged files (5 of 6)"));
            save(&mut harness, folder, "changes-panel-filtered-dark");
        }
    }
}

fn trailers_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    commit_as(path, "Ana", "ana@example.com", "Review the graph");
    commit_as(path, "Ben", "ben@example.com", "Tidy the sidebar");
    std::fs::write(path.join("new.txt"), "new\n").unwrap();
    git(path, &["add", "--", "new.txt"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    type_into(&mut harness, "Commit summary", "Add a new file");
    harness.get_by_label("Add trailers").click();
    wait(&mut harness, "the co-author rows", |h| shows_text(h, "Co-authored-by: Ana"));
    settle(&mut harness);
    save(&mut harness, folder, "add-trailers-menu-dark");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
}

fn commit_template_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let template = temp_dir();
    let file = template.path().join("message.txt");
    std::fs::write(&file, "Fix:\n\nDetails\n").unwrap();
    git(path, &["config", "commit.template", &file.to_string_lossy()]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    wait(&mut harness, "the commit template", |h| h.state().repo().is_some_and(|r| r.draft.summary == "Fix:"));
    wait(&mut harness, "the template label", |h| shows_text(h, "From commit.template"));
    save(&mut harness, folder, "commit-template-dark");
}

fn stash_inspector_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "changed\n").unwrap();
    std::fs::write(path.join("fresh.txt"), "fresh\n").unwrap();
    git(path, &["stash", "push", "-q", "-u", "-m", "Draft work"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label_contains("Draft work").click();
    wait(&mut harness, "the stash's files", |h| h.query_all_by_label("notes.txt").next().is_some());
    settle(&mut harness);
    harness.get_all_by_label("notes.txt").next().expect("the stashed file").click_secondary();
    wait(&mut harness, "the stash file's menu", |h| shows_text(h, "Restore this file from the stash"));
    settle(&mut harness);
    save(&mut harness, folder, "stash-file-menu-dark");
}

fn rebase_and_reword_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "keep.txt", "keep\n", "Keep this commit");
    commit_file(path, "change.txt", "change\n", "Change this commit");
    commit_file(path, "also.txt", "also\n", "Keep this one too");
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);

    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Interactive rebase from here").click();
    let action = "Action for Change this commit";
    wait(&mut harness, "the rebase plan", |h| h.query_by_role_and_label(Role::ComboBox, action).is_some());
    settle(&mut harness);
    harness.get_by_role_and_label(Role::ComboBox, action).click();
    settle(&mut harness);
    // Each choice explains itself on hover, so the Edit choice's help is shown before picking it.
    let edit_choice = harness.get_all_by_label("Edit").last().expect("the Edit choice").rect().center();
    harness.hover_at(edit_choice);
    wait(&mut harness, "the Edit choice's help", |h| shows_text(h, "Stop after this commit"));
    save(&mut harness, folder, "rebase-edit-choice-help-dark");
    harness.get_all_by_label("Edit").last().expect("the Edit choice").click();
    settle(&mut harness);
    save(&mut harness, folder, "rebase-window-edit-dark");
    harness.get_by_label("Cancel").click();
    wait(&mut harness, "the rebase window to close", |h| h.state().tools.iter().all(|t| t.title() != "Interactive rebase"));

    // The HEAD commit has its own menu; an older commit's Edit message opens the reword window.
    harness.get_by_label("Keep this commit").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Edit message").click();
    wait(&mut harness, "the message editor", |h| h.state().tools.iter().any(|t| t.title() == "Edit commit message"));
    wait(&mut harness, "the reworded commit to load", |h| shows_text(h, "Message for Keep this commit"));
    settle(&mut harness);
    save(&mut harness, folder, "edit-message-window-dark");
}

fn commit_menu_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    git(path, &["remote", "add", "origin", "https://github.com/daniaalnadir/NiceGit.git"]);
    std::fs::write(path.join("notes.txt"), "first\nsecond\nthird\n").unwrap();
    git(path, &["add", "--", "notes.txt"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Start the notes").click_secondary();
    wait(&mut harness, "the commit menu", |h| shows_text(h, "Save as ZIP"));
    settle(&mut harness);
    save(&mut harness, folder, "commit-menu-older-dark");
}

fn remote_branch_menu_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    git(path, &["push", "-q", "origin", "feature:review"]);
    git(path, &["fetch", "-q", "origin"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    filter_references(&mut harness, "review");
    wait(&mut harness, "the remote branch row", |h| h.query_all_by_label("review").next().is_some());
    harness.get_all_by_label("review").next().expect("the remote branch row").click_secondary();
    wait(&mut harness, "the remote branch menu", |h| shows_text(h, "Delete origin/review"));
    settle(&mut harness);
    save(&mut harness, folder, "remote-branch-menu-dark");
}

fn new_tag_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Add a second line").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Create tag here").click();
    wait(&mut harness, "the tag dialog", |h| h.query_by_role_and_label(Role::TextInput, "Tag name").is_some());
    type_into(&mut harness, "Tag name", "v1.2.0");
    harness.get_by_label("Push to remote").click();
    settle(&mut harness);
    save(&mut harness, folder, "new-tag-push-to-dark");
}

fn force_push_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let _remote = publish_to_bare(path);
    commit_file(path, "more.txt", "more\n", "Add a file to push");
    git(path, &["push", "-q", "origin", "main"]);
    git(path, &["commit", "-q", "--amend", "-m", "Add a file, reworded"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_all_by_label("main").next().expect("the main branch row").click_secondary();
    settle(&mut harness);
    save(&mut harness, folder, "branch-menu-force-push-dark");
    harness.get_by_label_contains("Force push").click();
    wait(&mut harness, "the force push confirmation", |h| h.state().dialog.is_some());
    settle(&mut harness);
    save(&mut harness, folder, "force-push-confirmation-dark");
}

fn settings_shots(folder: &Path) {
    let repo = repository();
    let mut harness = open_rendering_at(repo.path(), Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.state_mut().show_settings = true;
    settle(&mut harness);
    type_into(&mut harness, "GitHub Enterprise hosts", "git.example.com");
    harness.key_press(egui::Key::Enter);
    type_into(&mut harness, "GitHub Enterprise hosts", "not a host");
    settle(&mut harness);
    save(&mut harness, folder, "settings-enterprise-dark");
}

// MARK: Design review of the second batch of new interface pieces

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn review_screenshots_2() {
    let Some(folder) = review_folder() else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    pull_request_shots(&folder);
    go_to_file_shots(&folder);
    clone_shots(&folder);
    conflict_shots(&folder);
    save_stash_shots(&folder);
    squash_shots(&folder);
    line_history_shots(&folder);
    undo_history_shots(&folder);
    settings_scroll_shots(&folder);
}

/// Runs frames for up to `seconds` while `done` is false. For windows that may never finish
/// loading here, such as anything waiting on the GitHub CLI, so the render captures what shows.
fn run_until(harness: &mut App, seconds: u64, done: impl Fn(&App) -> bool) {
    let start = std::time::Instant::now();
    while !done(harness) && start.elapsed() < std::time::Duration::from_secs(seconds) {
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    harness.run_steps(3);
}

fn pull_request_shots(folder: &Path) {
    for (width, height) in [(1440.0, 900.0), (1100.0, 800.0)] {
        let repo = repository();
        let path = repo.path();
        git(path, &["remote", "add", "origin", "https://github.com/owner/repo.git"]);
        git(path, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
        git(path, &["config", "branch.feature.remote", "origin"]);
        git(path, &["config", "branch.feature.merge", "refs/heads/feature"]);
        let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(width, height));
        loaded(&mut harness);
        harness.get_by_label("feature").click_secondary();
        settle(&mut harness);
        harness.get_by_label_contains("Create pull request on GitHub").click();
        wait(&mut harness, "the pull request dialog", |h| h.state().pull_request.is_some());
        run_until(&mut harness, 5, |h| h.state().pull_request.as_ref().is_some_and(|d| d.settled()));
        save(&mut harness, folder, &format!("pull-request-dialog-{width}-dark"));
    }
}

fn go_to_file_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    std::fs::create_dir_all(path.join("src")).unwrap();
    std::fs::create_dir_all(path.join("docs")).unwrap();
    commit_file(path, "src/guide.md", "# Guide\n", "Add a guide");
    commit_file(path, "src/guide_tests.rs", "// tests\n", "Add guide tests");
    commit_file(path, "docs/guide-notes.txt", "notes\n", "Add guide notes");
    commit_file(path, "README.md", "# Readme\n", "Add a readme");
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::P);
    wait(&mut harness, "the file finder", |h| h.state().go_to_file.is_some());
    harness.event(egui::Event::Text("guide".into()));
    wait(&mut harness, "the file listing", |h| shows_text(h, "guide.md"));
    settle(&mut harness);
    save(&mut harness, folder, "go-to-file-dark");
}

fn clone_shots(folder: &Path) {
    let source = repository();
    let parent = temp_dir();
    let mut harness = open_rendering_at(source.path(), Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.state_mut().settings.clone_folder = Some(parent.path().join("Projects"));
    repository_menu(&mut harness, &folder_name(source.path()), "Clone repository");
    wait(&mut harness, "the clone dialog", |h| h.state().dialog.is_some());
    type_into(&mut harness, "Repository URL or local path", "https://github.com/owner/widgets.git");
    settle(&mut harness);
    save(&mut harness, folder, "clone-dialog-default-folder-dark");
    // The GitHub picker is left out: it lists the repositories of whoever's gh login is on the
    // machine, private ones included, which do not belong in a design screenshot.
}

/// Stops a merge of `feature` into main on a conflict in two files, from the feature's menu.
fn stop_a_merge_on_two_conflicts(harness: &mut App) {
    harness.get_by_label("feature").click_secondary();
    settle(harness);
    harness.get_by_label_contains("Merge into main").click();
    wait(harness, "the merge confirmation", |h| h.state().dialog.is_some());
    harness.get_by_label("Merge").click();
    idle(harness);
    wait(harness, "the operation banner", |h| h.query_by_label_contains("  notes.txt").is_some());
    wait(harness, "both conflicted files in the banner", |h| h.query_by_label_contains("  extra.txt").is_some());
    settle(harness);
}

fn conflict_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    git(path, &["switch", "-q", "feature"]);
    commit_file(path, "notes.txt", "first\nfrom feature\n", "Change notes on feature");
    commit_file(path, "extra.txt", "from feature\n", "Add extra on feature");
    git(path, &["switch", "-q", "main"]);
    commit_file(path, "extra.txt", "from main\n", "Add extra on main");
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    stop_a_merge_on_two_conflicts(&mut harness);
    save(&mut harness, folder, "conflict-operation-bar-dark");

    harness.get_by_label_contains("Resolve all").click();
    settle(&mut harness);
    save(&mut harness, folder, "conflict-resolve-all-menu-dark");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);

    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    save(&mut harness, folder, "conflict-file-menu-dark");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
}

fn save_stash_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nsecond\nstaged\n").unwrap();
    git(path, &["add", "--", "notes.txt"]);
    std::fs::write(path.join("fresh.txt"), "fresh\n").unwrap();
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    toolbar_button(&mut harness, "Stash");
    wait(&mut harness, "the stash dialog", |h| h.state().dialog.is_some());
    settle(&mut harness);
    save(&mut harness, folder, "save-stash-dialog-dark");
}

fn squash_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "one.txt", "one\n", "Squash one");
    commit_file(path, "two.txt", "two\n", "Squash two");
    commit_file(path, "three.txt", "three\n", "Squash three");
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Squash one").click_modifiers(egui::Modifiers::COMMAND);
    harness.step();
    harness.get_by_label("Squash three").click_modifiers(egui::Modifiers::COMMAND);
    harness.step();
    wait(&mut harness, "the marked commits bar", |h| shows_text(h, "2 commits selected"));
    settle(&mut harness);
    save(&mut harness, folder, "marked-commits-bar-dark");
    harness.get_by_label("Squash…").click();
    wait(&mut harness, "the squash window", |h| h.state().tools.iter().any(|t| t.title() == "Squash commits"));
    wait(&mut harness, "the squash plan", |h| shows_text(h, "Rewrite 3 commits on main"));
    settle(&mut harness);
    save(&mut harness, folder, "squash-window-dark");
}

fn line_history_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    commit_file(path, "notes.txt", "first\nsecond\nthird\n", "Add a third line");
    commit_file(path, "notes.txt", "first\nSECOND\nTHIRD\n", "Capitalise the last two lines");
    let head = git(path, &["rev-parse", "HEAD"]);
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Capitalise the last two lines").click();
    wait_for_commit_file(&mut harness, "notes.txt");
    harness.get_by_label("notes.txt").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Blame at this commit").click();
    let second_line = format!("{} · Test · SECOND", &head[..7]);
    wait(&mut harness, "the blame lines", |h| shows_text(h, &second_line));
    settle(&mut harness);
    harness.get_by_label(&second_line).click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("History of lines 2–3").click();
    wait(&mut harness, "the line history window", |h| h.state().tools.iter().any(|t| t.title() == "History of notes.txt lines 2–3"));
    wait(&mut harness, "the commits that changed the lines", |h| shows_text(h, "Add a third line · Test"));
    settle(&mut harness);
    save(&mut harness, folder, "line-history-window-dark");
}

fn undo_history_shots(folder: &Path) {
    let repo = repository();
    let path = repo.path();
    let mut harness = open_rendering_at(path, Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    for (text, summary) in [("first\nsecond\nthird\n", "Add a third line"), ("first\nsecond\nthird\nfourth\n", "Add a fourth line")] {
        std::fs::write(path.join("notes.txt"), text).unwrap();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::R);
        wait(&mut harness, "the changed file to be listed", |h| h.state().snapshot().is_some_and(|s| !s.status.is_empty()));
        idle(&mut harness);
        harness.get_by_label("Stage All Changes").click();
        idle(&mut harness);
        type_into(&mut harness, "Commit summary", summary);
        wait(&mut harness, "the commit button", |h| shows_text(h, "Commit 1 file to main"));
        harness.get_by_label_contains("Commit 1 file to main").click();
        idle(&mut harness);
    }
    settle(&mut harness);
    harness.get_by_label("Undo history options").click();
    settle(&mut harness);
    save(&mut harness, folder, "undo-history-menu-dark");
}

fn settings_scroll_shots(folder: &Path) {
    let repo = repository();
    let mut harness = open_rendering_at(repo.path(), Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.state_mut().show_settings = true;
    settle(&mut harness);
    let clone_into = harness.query_all(By::new().role(Role::Label).value("Clone into")).next().expect("Clone into").rect().center();
    harness.hover_at(clone_into);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -260.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    settle(&mut harness);
    save(&mut harness, folder, "settings-clone-into-dark");
}

/// The main window and Settings in each translated language, to check that labels fit.
#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn language_screenshots() {
    use crate::settings::Language;
    let Some(folder) = review_folder() else { return };
    let made = repository();
    std::fs::write(made.path().join("notes.txt"), "a change\n").unwrap();
    for (code, language) in
        [("de", Language::German), ("fr", Language::French), ("ja", Language::Japanese), ("zh", Language::ChineseSimplified)]
    {
        let mut harness = open_rendering(made.path(), Appearance::Light);
        let ctx = harness.ctx.clone();
        // As in the app: a character drawn before its font arrives shows as a box, not a panic.
        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
        harness.state_mut().set_language(&ctx, language);
        // Test builds skip the app's background font read, so the font is added here.
        let locale = language.resolve();
        if let Some(bytes) = crate::i18n::load_cjk_font(locale) {
            crate::i18n::install_cjk_font(&ctx, locale, bytes);
        }
        save(&mut harness, &folder, &format!("language-{code}-main"));
        harness.state_mut().show_settings = true;
        save(&mut harness, &folder, &format!("language-{code}-settings"));
        harness.state_mut().set_language(&ctx, Language::English);
    }
}

/// The first-run welcome, the identity page, and the tour's steps, for design review.
#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn onboarding_screenshots() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let settings = temp_dir();
    let identity = settings.path().join("gitconfig");
    std::fs::write(&identity, "[user]\n\tname = Alex Example\n\temail = alex@example.com\n").unwrap();
    let parent = temp_dir();
    let parent_path = parent.path().to_path_buf();
    let mut harness = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).wgpu().build_eframe(move |cc| {
        let mut app = NiceGitApp::new(cc, None);
        app.settings.appearance = Appearance::Dark;
        app.settings.onboarding_done = false;
        app.onboarding = Some(crate::ui::onboarding::Onboarding::intro());
        app.identity_file = Some(identity.clone());
        app.practice_parent = Some(parent_path.clone());
        app
    });
    save(&mut harness, &folder, "onboarding-1-intro");
    harness.get_by_label("Start the tour").click();
    save(&mut harness, &folder, "onboarding-2-identity");
    harness.get_by_label("Use these for my commits").click();
    wait(&mut harness, "the practice repository", |h| h.state().snapshot().is_some());
    save(&mut harness, &folder, "onboarding-3-history");
    for (name, _) in [
        ("onboarding-4-sidebar", ()),
        ("onboarding-5-changes", ()),
        ("onboarding-6-commit", ()),
        ("onboarding-7-toolbar", ()),
        ("onboarding-8-palette", ()),
        ("onboarding-9-done", ()),
    ] {
        harness.get_by_label("Next").click();
        save(&mut harness, &folder, name);
    }
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn worktree_screenshots() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let path = repo.path();
    let place = temp_dir();
    let review = place.path().join("review-login");
    let agent = path.join(".claude").join("worktrees").join("agent-7f3a");
    let detached = place.path().join("bisect-check");
    git(path, &["worktree", "add", "-q", "-b", "review/login", &review.to_string_lossy()]);
    git(path, &["worktree", "add", "-q", "-b", "agent/fix-search", &agent.to_string_lossy()]);
    git(path, &["worktree", "add", "-q", "--detach", &detached.to_string_lossy(), "HEAD~1"]);
    git(path, &["worktree", "lock", "--reason", "claude agent agent-7f3a (pid 4242)", &agent.to_string_lossy()]);
    std::fs::write(agent.join("notes.txt"), "agent edit\n").unwrap();
    std::fs::write(agent.join("search.rs"), "fn search() {}\n").unwrap();
    let mut harness = open_rendering(path, Appearance::Dark);
    run_until(&mut harness, 10, |h| h.state().repo().is_some_and(|r| r.worktree_summaries.len() >= 4));
    save(&mut harness, &folder, "worktrees-1-main");
    harness.state_mut().tools.push(Box::new(crate::tools::worktrees::WorktreesWindow::new()));
    harness.run_steps(4);
    run_until(&mut harness, 10, |h| shows_text(h, "untracked"));
    save(&mut harness, &folder, "worktrees-2-window");
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn theme_screenshots() {
    use crate::theme::ColorTheme;
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nchanged\n").unwrap();
    for (theme, appearance, name) in [
        (ColorTheme::Blossom, Appearance::Light, "theme-1-blossom-light"),
        (ColorTheme::Lavender, Appearance::Dark, "theme-2-lavender-dark"),
        (ColorTheme::Mint, Appearance::Light, "theme-3-mint-light"),
        (ColorTheme::Sky, Appearance::Dark, "theme-4-sky-dark"),
    ] {
        let mut harness = open_rendering(path, appearance);
        harness.state_mut().settings.color_theme = theme;
        harness.state_mut().settings.graph_palette = crate::theme::GraphPalette::Pastel;
        harness.state_mut().show_settings = name.ends_with("light");
        harness.run_steps(6);
        save(&mut harness, &folder, name);
    }
    let settings = temp_dir();
    let identity = settings.path().join("gitconfig");
    std::fs::write(&identity, "[user]\n\tname = Alex Example\n\temail = alex@example.com\n").unwrap();
    for (theme, appearance, name) in
        [(ColorTheme::Peach, Appearance::Light, "theme-5-sprig-peach"), (ColorTheme::Lavender, Appearance::Dark, "theme-6-sprig-lavender")]
    {
        let identity = identity.clone();
        let mut harness = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).wgpu().build_eframe(move |cc| {
            let mut app = NiceGitApp::new(cc, None);
            app.settings.appearance = appearance;
            app.settings.color_theme = theme;
            app.settings.onboarding_done = false;
            app.onboarding = Some(crate::ui::onboarding::Onboarding::intro());
            app.identity_file = Some(identity);
            app
        });
        harness.run_steps(8);
        save(&mut harness, &folder, name);
    }
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn error_details_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let mut harness = open_rendering(repo.path(), Appearance::Dark);
    let text = "Could not push main: the remote rejected it.".to_string();
    harness.state_mut().notice = Some(crate::app::Notice {
        text: text.clone(),
        is_error: true,
        action: None,
        detail: Some("To github.com:example/app.git\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to 'github.com:example/app.git'\nhint: Updates were rejected because the remote contains work that you do not\nhint: have locally. Integrate the remote changes (e.g.\nhint: 'git pull ...') before pushing again.".into()),
    });
    harness.state_mut().expanded_notice = Some(text);
    save(&mut harness, &folder, "error-details");
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn stash_graph_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "first\nsecond\nwork in progress\n").unwrap();
    git(path, &["stash", "push", "-q"]);
    std::fs::write(path.join("notes.txt"), "first\nsecond\ntry another idea\n").unwrap();
    git(path, &["stash", "push", "-q", "-m", "Try another layout"]);
    git(path, &["commit", "-q", "--allow-empty", "-m", "Later work"]);
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut harness = open_rendering(path, appearance);
        harness.state_mut().settings.show_stashes = true;
        harness.run_steps(6);
        save(&mut harness, &folder, &format!("stash-graph-{appearance:?}"));
    }
}

#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn toolbar_width_screenshots() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    for width in [1800.0, 1440.0, 1100.0, 900.0] {
        let mut harness = open_rendering_at(repo.path(), Appearance::Dark, egui::vec2(width, 700.0));
        harness.run_steps(6);
        save(&mut harness, &folder, &format!("toolbar-{width}"));
    }
}

/// The README's image: the website's demo repository in Blossom, light, with pastel graph
/// colours, at twice the scale. Build the repository with `scripts/website-demo-repository.sh`
/// and pass its `Weather` folder as `NICEGIT_SCREENSHOT_REPO`.
#[test]
#[ignore = "renders the README screenshot; run on request"]
fn readme_screenshot() {
    let (Some(folder), Some(repo)) =
        (std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from), std::env::var_os("NICEGIT_SCREENSHOT_REPO").map(PathBuf::from))
    else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder and NICEGIT_SCREENSHOT_REPO to the demo repository.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_eframe(move |cc| NiceGitApp::new(cc, Some(repo)));
    harness.state_mut().settings.appearance = Appearance::Light;
    harness.state_mut().settings.color_theme = crate::theme::ColorTheme::Blossom;
    harness.state_mut().settings.graph_palette = crate::theme::GraphPalette::Pastel;
    // The repositories column would show the demo's temporary path, and its width leaves the
    // toolbar too little room for Fetch, Pull, and Push.
    harness.state_mut().settings.show_repositories = false;
    loaded(&mut harness);
    settle(&mut harness);
    save(&mut harness, &folder, "nicegit-blossom-light");
}

/// A long side-by-side diff with changes spread through it, for the Before and After headings and
/// the change overview beside the scroll bar.
#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn diff_overview_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let path = repo.path();
    let original: Vec<String> = (1..=320).map(|n| format!("let value_{n} = compute({n});")).collect();
    std::fs::write(path.join("long.rs"), original.join("\n") + "\n").unwrap();
    git(path, &["add", "long.rs"]);
    git(path, &["commit", "-q", "-m", "Add a long file"]);
    let mut changed = original.clone();
    for n in [12, 13, 14, 90, 91, 170, 240, 241, 242, 243, 300] {
        changed[n] = format!("let value_{n} = compute_faster({n}, &cache);");
    }
    changed.insert(60, "// A note added in the middle.".into());
    changed.remove(200);
    std::fs::write(path.join("long.rs"), changed.join("\n") + "\n").unwrap();
    for appearance in [Appearance::Light, Appearance::Dark] {
        let mut wide = open_rendering_at(path, appearance, egui::vec2(1920.0, 1080.0));
        wide.state_mut().settings.split_diff = true;
        wide.get_all_by_label("long.rs").next().expect("the changed file").click();
        wait(&mut wide, "the diff", |h| h.state().repo().is_some_and(|r| r.diff.is_some() && !r.diff_loading));
        save(&mut wide, &folder, &format!("diff-overview-{appearance:?}"));
    }
}

/// The Help menu, and the Check for updates window when NiceGit is up to date and after it has
/// installed a newer version.
#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn help_menu_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    for appearance in [Appearance::Light, Appearance::Dark] {
        let mut app = open_rendering_at(repo.path(), appearance, egui::vec2(1440.0, 900.0));
        app.get_by_label("Help").click();
        wait(&mut app, "the Help menu", |h| h.query_by_label_contains("Check for updates…").is_some());
        save(&mut app, &folder, &format!("help-menu-{appearance:?}"));

        app.get_by_label_contains("Check for updates…").click();
        wait(&mut app, "the check", |h| h.state().update_check.is_none());
        app.state_mut().receive_latest_release(&format!("v{}", crate::updates::CURRENT_VERSION));
        wait(&mut app, "up to date", |h| h.query_by_label("NiceGit is up to date.").is_some());
        save(&mut app, &folder, &format!("update-up-to-date-{appearance:?}"));

        app.state_mut().receive_latest_release("v2.9.0");
        app.state_mut().installed_update =
            Some(("2.9.0".into(), crate::install::Installed::AppImage(repo.path().join("NiceGit.AppImage"))));
        wait(&mut app, "installed", |h| h.query_all_by_label("NiceGit 2.9.0 is installed.").next().is_some());
        save(&mut app, &folder, &format!("update-installed-{appearance:?}"));
    }
}

/// The force push confirmation with its warning and tick, and the graph label's reset submenu.
#[test]
#[ignore = "renders design-review screenshots; run on request"]
fn force_push_and_reset_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    force_push_shots(&folder);
    let repo = repository();
    let path = repo.path();
    git(path, &["branch", "older"]);
    commit_file(path, "more.txt", "more\n", "A commit only on main");
    let mut harness = open_rendering_at(path, Appearance::Light, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Branch label older").click_secondary();
    settle(&mut harness);
    harness.get_by_label_contains("Reset main to older").click();
    settle(&mut harness);
    save(&mut harness, &folder, "graph-label-reset-menu-light");
    harness.get_by_label_contains("Hard: discard local changes").click();
    wait(&mut harness, "the reset window", |h| h.state().tools.iter().any(|t| t.title().starts_with("Reset to ")));
    settle(&mut harness);
    save(&mut harness, &folder, "graph-label-reset-hard-light");
}

#[test]
#[ignore = "renders screenshots; set NICEGIT_SCREENSHOTS"]
fn profiles_screenshot() {
    let Some(folder) = std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder to render screenshots.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let repo = repository();
    let mut harness = open_rendering_at(repo.path(), Appearance::Dark, egui::vec2(1440.0, 900.0));
    loaded(&mut harness);
    harness.get_by_label("Profile: No profile").click();
    settle(&mut harness);
    harness.get_by_label_contains("New profile…").click();
    settle(&mut harness);
    type_into(&mut harness, "Profile name", "Work");
    let form = &mut harness.state_mut().profile_form;
    form.author_name = "Ada Lovelace".into();
    form.author_email = "ada@work.example".into();
    settle(&mut harness);
    save(&mut harness, &folder, "profiles-new-dark");
    harness.get_by_label("Create profile").click();
    settle(&mut harness);
    wait(&mut harness, "the profile's identity", |h| h.query_all_by_label_contains("Committing as Ada Lovelace").next().is_some());
    harness.get_by_label("Profile: Work").click();
    settle(&mut harness);
    save(&mut harness, &folder, "profiles-picker-dark");
    harness.get_by_label_contains("Manage profiles…").click();
    settle(&mut harness);
    save(&mut harness, &folder, "profiles-manage-dark");
}

/// The website's screenshots: the demo repository from `scripts/website-demo-repository.sh` in
/// five colour themes, each showing a different part of the app, at twice the scale. Pass the
/// repository's `Weather` folder as `NICEGIT_SCREENSHOT_REPO`.
#[test]
#[ignore = "renders the website screenshots; run on request"]
fn website_screenshots() {
    use crate::theme::{ColorTheme, GraphPalette};
    let (Some(folder), Some(repo)) =
        (std::env::var_os("NICEGIT_SCREENSHOTS").map(PathBuf::from), std::env::var_os("NICEGIT_SCREENSHOT_REPO").map(PathBuf::from))
    else {
        eprintln!("Set NICEGIT_SCREENSHOTS to a folder and NICEGIT_SCREENSHOT_REPO to the demo repository.");
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let open = |theme: ColorTheme, appearance: Appearance| -> App {
        let repo = repo.clone();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .with_pixels_per_point(2.0)
            .wgpu()
            .build_eframe(move |cc| NiceGitApp::new(cc, Some(repo)));
        let settings = &mut harness.state_mut().settings;
        settings.appearance = appearance;
        settings.color_theme = theme;
        settings.graph_palette = GraphPalette::Pastel;
        // The repositories column would show the demo's temporary path.
        settings.show_repositories = false;
        loaded(&mut harness);
        run_until(&mut harness, 10, |h| h.state().repo().is_some_and(|r| r.worktree_summaries.len() >= 3));
        settle(&mut harness);
        harness
    };

    // The whole window: history, worktrees with their agents, and the changes.
    let mut harness = open(ColorTheme::Blossom, Appearance::Light);
    save(&mut harness, &folder, "site-history-blossom");

    // A changed file's diff, ready to stage line by line.
    let mut harness = open(ColorTheme::Mint, Appearance::Light);
    harness.get_all_by_label("App/TodayView.swift").next().expect("the changed file").click();
    wait(&mut harness, "the diff", |h| h.state().repo().is_some_and(|r| r.diff.is_some() && !r.diff_loading));
    settle(&mut harness);
    save(&mut harness, &folder, "site-diff-mint");

    // Settings, with the colour themes to choose from.
    let mut harness = open(ColorTheme::Sky, Appearance::Light);
    harness.state_mut().show_settings = true;
    run_until(&mut harness, 2, |_| false);
    save(&mut harness, &folder, "site-settings-sky");

    // Insights: commits over time, authors, and the files that change most.
    let mut harness = open(ColorTheme::Peach, Appearance::Light);
    harness
        .state_mut()
        .open_tool(Box::new(crate::tools::insights::InsightsWindow::with_period(nicegit_core::insights::InsightsPeriod::Days30)));
    run_until(&mut harness, 10, |h| shows_text(h, "Most changed files"));
    run_until(&mut harness, 2, |_| false);
    save(&mut harness, &folder, "site-insights-peach");

    // Agents: a task ready to hand to Claude Code, and the two agents' worktrees with their progress.
    let mut harness = open(ColorTheme::Blossom, Appearance::Light);
    harness.state_mut().open_tool(Box::new(crate::tools::agents::AgentsWindow::new()));
    run_until(&mut harness, 10, |h| shows_text(h, "Agent worktrees"));
    crate::ui_tests::type_into(&mut harness, "Task", "Add a 7-day forecast screen, with a test for the week's highs and lows");
    // A home folder in place of the demo's temporary path.
    crate::ui_tests::replace_text(&mut harness, "Parent folder", "/Users/ada/Projects/Weather.worktrees");
    run_until(&mut harness, 10, |h| shows_text(h, "since main"));
    run_until(&mut harness, 2, |_| false);
    save(&mut harness, &folder, "site-agents-blossom");

    // Lavender, dark: the same history after dark.
    let mut harness = open(ColorTheme::Lavender, Appearance::Dark);
    save(&mut harness, &folder, "site-history-lavender-dark");
}

#[test]
#[ignore = "renders the review workspace on request"]
fn desk_screenshots() {
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "A clearer description\n").unwrap();
    for width in [900., 1440.] {
        let mut app = open_rendering_at(repo.path(), Appearance::Dark, egui::vec2(width, 900.));
        save(&mut app, &folder, &format!("overview-{width}"));
        app.state_mut().ask_about(String::new());
        save(&mut app, &folder, &format!("assistant-{width}"));
    }
}

#[test]
#[ignore = "renders the reading windows on request"]
fn reading_screenshots() {
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "A clearer description\n").unwrap();
    for (name, size, appearance) in [
        ("dark", egui::vec2(1440., 900.), Appearance::Dark),
        ("light", egui::vec2(1100., 720.), Appearance::Light),
        ("compact", egui::vec2(900., 640.), Appearance::Dark),
    ] {
        let mut app = open_rendering_at(repo.path(), appearance, size);
        app.state_mut().show_settings = true;
        save(&mut app, &folder, &format!("settings-{name}"));
        app.state_mut().show_settings = false;
        app.state_mut().ask_about(String::new());
        save(&mut app, &folder, &format!("ask-{name}"));
    }
}

#[test]
#[ignore = "renders tool windows for visual review"]
fn tool_window_screenshots() {
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "A change to review\n").unwrap();
    for (name, appearance, size) in
        [("dark", Appearance::Dark, egui::vec2(1440., 900.)), ("small", Appearance::Light, egui::vec2(900., 640.))]
    {
        let mut app = open_rendering_at(repo.path(), appearance, size);
        for command in [
            "Keyboard shortcuts",
            "Agents",
            "Worktrees",
            "Insights",
            "Repository settings",
            "Git settings",
            "Profiles",
            "Stashes",
            "GitFlow",
            "Git LFS",
            "Clone repository…",
            "Search history",
            "Submodules",
            "Apply patch",
        ] {
            let ctx = app.ctx.clone();
            if command == "Apply patch" {
                app.state_mut().open_tool(Box::new(crate::tools::apply_patch::ApplyPatchWindow::new(None)));
            } else if command == "Profiles" {
                app.state_mut().show_profiles = true;
            } else {
                app.state_mut().run_palette_command(command, &ctx);
            }
            app.run_steps(6);
            save(&mut app, &folder, &format!("{name}-{command}"));
            let state = app.state_mut();
            state.show_profiles = false;
            state.show_shortcuts = false;
            state.dialog = None;
            state.tools.clear();
            app.run_steps(3);
        }
    }
}

#[test]
#[ignore = "renders the local Mission Control review"]
fn mission_screenshots() {
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "Review the local changes\n").unwrap();
    std::fs::write(repo.path().join("lib.rs"), "pub fn display_message() {}\n").unwrap();
    for (name, mode, width, height) in [("desktop", Appearance::Dark, 1440., 900.), ("compact", Appearance::Light, 900., 640.)] {
        let mut h = open_rendering_at(repo.path(), mode, egui::vec2(width, height));
        h.state_mut().mission.open = true;
        for (i, page) in [
            "Overview",
            "Agent queue",
            "Sessions",
            "Notifications",
            "Simulate merge",
            "Time Machine",
            "Review",
            "Commit plan",
            "Health",
            "Environment",
            "Release",
            "Git guide",
            "MCP server",
        ]
        .iter()
        .enumerate()
        {
            h.state_mut().mission.show_for_test(i);
            h.run_steps(6);
            std::thread::sleep(std::time::Duration::from_millis(120));
            save(&mut h, &folder, &format!("{name}-{page}"));
        }
    }
}

#[test]
#[ignore = "renders Ask AI answers and queue results on request"]
fn ai_result_screenshots() {
    use nicegit_core::ai_message::Answer;
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    std::fs::write(repo.path().join("notes.txt"), "A clearer description\n").unwrap();
    std::fs::write(repo.path().join(".env"), "TOKEN=secret\n").unwrap();
    let keys = temp_dir();
    let key = keys.path().join("key");
    crate::claude::save_key(&key, "sk-ant-test").unwrap();
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let root = std::path::Path::new(&git(repo.path(), &["rev-parse", "--show-toplevel"])).display().to_string();
    for (name, mode, size) in
        [("desktop", Appearance::Dark, egui::vec2(1440., 900.)), ("compact", Appearance::Light, egui::vec2(900., 640.))]
    {
        let mut h = open_rendering_at(repo.path(), mode, size);
        h.state_mut().key_file = Some(key.clone());
        h.state_mut().asker = |_| {
            Ok(Answer {
                text: "## Review\n\nThe change to `notes.txt` is small and matches the goal.\n\n- **Unverified:** no test covers `notes.txt:1`.\n- The new `.env` file is untracked. Add it to `.gitignore`.\n\n```\ngit check-ignore .env\n```\nShows whether Git ignores the file.".into(),
                shortened: false,
            })
        };
        h.state_mut().ask_about(String::new());
        h.run_steps(6);
        h.get_by_label("Review").click();
        wait(&mut h, "evidence", |h| h.state().repos[h.state().active].desk.auto.is_some());
        settle(&mut h);
        save(&mut h, &folder, &format!("{name}-ask-ready"));
        h.get_by_label("Ask Claude").click();
        wait(&mut h, "the answer", |h| has_label(h, "Copy answer"));
        h.run_steps(20);
        save(&mut h, &folder, &format!("{name}-ask-answer"));
        let active = h.state().active;
        h.state_mut().repos[active].desk.assistant = false;
        h.state_mut().settings.mission.seed_for_test(&root, &head);
        h.state_mut().mission.open = true;
        for (page, title) in [(1, "queue"), (2, "sessions")] {
            h.state_mut().mission.show_for_test(page);
            h.run_steps(8);
            save(&mut h, &folder, &format!("{name}-{title}"));
        }
    }
}

#[test]
#[ignore = "renders update preferences and release highlights"]
fn update_design_screenshots() {
    let Some(folder) = review_folder() else { return };
    let repo = repository();
    crate::install::METHOD_OVERRIDE
        .with(|value| *value.borrow_mut() = Some(nicegit_core::install::InstallMethod::MacBundle(repo.path().join("NiceGit.app"))));
    for (name, appearance, size) in
        [("dark", Appearance::Dark, egui::vec2(1440., 900.)), ("light", Appearance::Light, egui::vec2(900., 640.))]
    {
        let mut h = open_rendering_at(repo.path(), appearance, size);
        h.state_mut().new_version_notice = true;
        save(&mut h, &folder, &format!("notice-{name}"));
        h.state_mut().open_highlights();
        save(&mut h, &folder, &format!("whats-new-{name}"));
        h.state_mut().show_whats_new = false;
        h.state_mut().show_settings = true;
        save(&mut h, &folder, &format!("preferences-{name}"));
        h.get_by_role_and_label(Role::ComboBox, "Update preference").click();
        save(&mut h, &folder, &format!("options-{name}"));
    }
}
