//! Interface tests for profiles: each has its own tabs, and commits in its repositories use its
//! name and email.

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

use crate::app::NiceGitApp;
use crate::ui_tests::*;

type App = Harness<'static, NiceGitApp>;

/// Whether any text on screen contains `text`.
fn shows(harness: &App, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

/// Opens New profile from the picker, names the profile, sets its identity, and creates it.
fn create_profile(harness: &mut App, name: &str, author: (&str, &str), start_with_tabs: bool) {
    harness.get_by_label("Profile: No profile").click();
    settle(harness);
    harness.get_by_label_contains("New profile…").click();
    wait(harness, "the profile form", |h| h.state().profile_form.open);
    type_into(harness, "Profile name", name);
    // The identity starts from the repository's; the test sets its own.
    let form = &mut harness.state_mut().profile_form;
    form.author_name = author.0.into();
    form.author_email = author.1.into();
    form.start_with_tabs = start_with_tabs;
    harness.get_by_label("Create profile").click();
    settle(harness);
}

#[test]
fn commits_in_a_profile_use_its_name_and_email() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    create_profile(&mut harness, "Work", ("Work Name", "work@example.com"), true);
    assert_eq!(harness.state().settings.active_profile.as_deref(), Some("Work"));
    wait(&mut harness, "the profile's identity in the commit box", |h| shows(h, "Committing as Work Name <work@example.com>"));

    // A commit NiceGit makes in the profile's repository carries the profile's identity, and the
    // repository's own settings stay as they were.
    let own = git(repo.path(), &["config", "user.email"]);
    let client = nicegit_core::GitClient::new();
    client.run(&["commit", "-q", "--allow-empty", "-m", "From the profile"], repo.path()).unwrap();
    assert_eq!(git(repo.path(), &["log", "-1", "--format=%an <%ae>"]), "Work Name <work@example.com>");
    assert_eq!(git(repo.path(), &["config", "user.email"]), own);
}

#[test]
fn switching_profiles_swaps_the_open_tabs() {
    let first = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    let first_path = harness.state().repos[0].path.clone();

    // A new profile that starts empty closes the tabs, which wait under No profile.
    create_profile(&mut harness, "Personal", ("Me", "me@example.com"), false);
    assert!(harness.state().repos.is_empty(), "the new profile starts with no tabs");

    let second = repository();
    harness.state_mut().open(second.path().to_path_buf());
    loaded(&mut harness);

    harness.get_by_label("Profile: Personal").click();
    settle(&mut harness);
    harness.get_by_label("No profile").click();
    settle(&mut harness);
    let paths: Vec<_> = harness.state().repos.iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths, vec![first_path.clone()], "No profile's tab is back");

    // And back again: Personal kept its own tab.
    harness.get_by_label("Profile: No profile").click();
    settle(&mut harness);
    harness.get_by_label("Personal").click();
    settle(&mut harness);
    let paths: Vec<_> = harness.state().repos.iter().map(|r| r.path.clone()).collect();
    assert_eq!(paths.len(), 1);
    assert_ne!(paths[0], first_path);
    let notice = harness.state().notice.as_ref().map(|notice| notice.text.clone()).unwrap_or_default();
    assert!(notice.contains("Switched to Personal."), "{notice}");
}

#[test]
fn deleting_the_profile_in_use_keeps_its_tabs_and_stops_its_identity() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    create_profile(&mut harness, "Work", ("Work Name", "work@example.com"), true);
    harness.state_mut().show_profiles = true;
    settle(&mut harness);
    harness.get_by_label("Delete…").click();
    settle(&mut harness);
    harness.get_by_label("Delete profile").click();
    settle(&mut harness);
    assert!(harness.state().settings.profiles.is_empty());
    assert_eq!(harness.state().repos.len(), 1, "the tab stays open");
    assert_eq!(nicegit_core::runner::profile_identity_for(repo.path()), None);
}

/// Keeps saved settings in memory, as eframe's storage would on disk.
#[derive(Default)]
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

#[test]
fn saving_the_app_keeps_the_open_tabs_in_the_profile_in_use() {
    let first = repository();
    let mut harness = open(first.path());
    loaded(&mut harness);
    create_profile(&mut harness, "Work", ("Work Name", "work@example.com"), true);
    let second = repository();
    harness.state_mut().open(second.path().to_path_buf());
    loaded(&mut harness);

    // Quitting in Work, without switching away, still records both of its tabs.
    let mut storage = MemoryStorage::default();
    eframe::App::save(harness.state_mut(), &mut storage);
    let open: Vec<_> = harness.state().repos.iter().map(|r| r.path.clone()).collect();
    let work = harness.state().settings.profiles.iter().find(|profile| profile.name == "Work").unwrap();
    assert_eq!(work.repositories, open);
    assert_eq!(work.active, 1);
}
