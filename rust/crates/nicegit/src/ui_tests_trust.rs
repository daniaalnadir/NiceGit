//! Interface tests for the trust prompt: a repository whose own Git settings run programs is not
//! read until the person chooses. Its `core.fsmonitor` program writes a marker file when it runs,
//! so each test checks that the marker appears only after the person trusts the repository.

use std::path::{Path, PathBuf};

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use nicegit_core::repo_trust::{fingerprint, RiskySetting};

use crate::app::NiceGitApp;
use crate::ui_tests::*;

/// The program the test repositories name as their file monitor: it creates the marker file. Git
/// appends its own arguments, which `sh -c` ignores; a plain `touch` would create files named after
/// them inside the repository, and the watcher would keep reloading it.
fn marker_command(marker: &Path) -> String {
    format!("sh -c 'touch \"$0\"' '{}'", marker.display())
}

/// A repository whose local configuration runs `marker_command` as its file monitor.
fn risky_repository(marker: &Path) -> tempfile::TempDir {
    let repo = repository();
    git(repo.path(), &["config", "core.fsmonitor", &marker_command(marker)]);
    repo
}

fn prompt_shown(harness: &Harness<'static, NiceGitApp>) -> bool {
    shows(harness, "Trust this repository?")
}

fn shows(harness: &Harness<'static, NiceGitApp>, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

#[test]
fn a_repository_with_a_program_setting_waits_and_declining_closes_it_without_running_it() {
    let outside = temp_dir();
    let marker = outside.path().join("RAN");
    let repo = risky_repository(&marker);
    let mut harness = open(repo.path());

    wait(&mut harness, "the trust prompt", prompt_shown);
    assert!(shows(&harness, "core.fsmonitor"), "the prompt lists the setting");
    assert!(shows(&harness, "Waiting for you to trust this repository"), "the tab says it is waiting");
    assert!(!marker.exists(), "nothing runs before the person answers");

    harness.get_by_label("Don't open").click();
    wait(&mut harness, "the tab to close", |h| h.state().repos.is_empty());
    settle(&mut harness);
    assert!(!marker.exists(), "declining never runs the setting");
    let key = harness.state().settings.trusted_repositories.clone();
    assert!(key.is_empty(), "declining saves nothing: {key:?}");
}

#[test]
fn trusting_opens_the_repository_and_remembers_its_settings() {
    let outside = temp_dir();
    let marker = outside.path().join("RAN");
    let repo = risky_repository(&marker);
    let mut harness = open(repo.path());

    wait(&mut harness, "the trust prompt", prompt_shown);
    assert!(!marker.exists(), "nothing runs before the person answers");

    harness.get_by_label("Trust and open").click();
    loaded(&mut harness);
    settle(&mut harness);
    assert!(marker.exists(), "once trusted, reading the repository runs its setting");
    assert!(!prompt_shown(&harness), "the prompt closes");
    assert_eq!(harness.state().repos.len(), 1);
    let setting = RiskySetting { key: "core.fsmonitor".into(), value: marker_command(&marker), origin: String::new() };
    // The tab's path is the canonical one (on macOS, /private/var rather than /var).
    let tab = harness.state().repos[0].path.to_string_lossy().into_owned();
    let saved = harness.state().settings.trusted_repositories.get(&tab).cloned();
    assert_eq!(saved, Some(fingerprint(&[setting])), "the trusted settings are saved");
}

#[test]
fn a_trusted_repository_opens_without_the_prompt() {
    let outside = temp_dir();
    let marker = outside.path().join("RAN");
    let repo = risky_repository(&marker);
    let setting = RiskySetting { key: "core.fsmonitor".into(), value: marker_command(&marker), origin: String::new() };
    let path: PathBuf = repo.path().to_path_buf();
    // The trust saved before the app is built, so its first check already finds it: the check
    // reads the settings only when a frame draws, and no frame has run yet.
    let mut harness = Harness::builder().with_size(egui::vec2(1440.0, 900.0)).build_eframe(move |cc| {
        let mut app = NiceGitApp::new(cc, Some(path));
        app.settings.auto_fetch_minutes = 0;
        let tab = app.repos[0].path.to_string_lossy().into_owned();
        app.settings.trusted_repositories.insert(tab, fingerprint(&[setting]));
        app
    });
    loaded(&mut harness);
    assert!(!prompt_shown(&harness), "trusted settings open without asking");
}

#[test]
fn an_ordinary_repository_opens_without_the_prompt() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    assert!(!prompt_shown(&harness));
    assert_eq!(harness.state().snapshot().map(|s| s.name.clone()), Some(folder_name(repo.path())));
}
