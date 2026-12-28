//! Interface tests for the Help menu and its Check for updates window, including all three
//! delivery modes. Nothing reaches the network: the check's answer is handed in, the install
//! method is injected, and the release files come from stand-ins.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use nicegit_core::install::{asset_name, sha256_file, InstallMethod, CHECKSUM_MISMATCH};

use crate::app::NiceGitApp;
use crate::install::{Source, METHOD_OVERRIDE, SOURCE_OVERRIDE};
use crate::ui_tests::*;
use crate::updates::CURRENT_VERSION;

type Log = Arc<Mutex<Vec<(String, PathBuf)>>>;

/// The bytes the stand-in release's AppImage holds.
const NEW_BUILD: &[u8] = b"the new build";

fn inject_method(method: InstallMethod) {
    METHOD_OVERRIDE.with(|slot| *slot.borrow_mut() = Some(method));
}

/// A stand-in release whose download writes `bytes`, listed with the checksum of `listed`.
fn release(log: Log, bytes: &'static [u8], listed: &'static [u8]) -> Source {
    let folder = tempfile::tempdir().unwrap();
    let probe = folder.path().join("probe");
    std::fs::write(&probe, listed).unwrap();
    let sum = sha256_file(&probe).unwrap();
    Source {
        checksums: Arc::new(move |version: &str| -> Result<String, String> {
            let names = [("macos", "aarch64"), ("windows", "x86_64"), ("linux", "x86_64"), ("linux", "aarch64")];
            let lines: Vec<String> =
                names.iter().filter_map(|(os, arch)| asset_name(version, os, arch)).map(|name| format!("{sum}  {name}")).collect();
            Ok(lines.join("\n") + "\n")
        }),
        download: Arc::new(move |url: &str, dest: &Path| {
            log.lock().unwrap().push((url.to_string(), dest.to_path_buf()));
            std::fs::write(dest, bytes).map_err(|error| error.to_string())
        }),
    }
}

fn use_release(source: Source) {
    SOURCE_OVERRIDE.with(|slot| *slot.borrow_mut() = Some(source));
}

fn new_log() -> Log {
    Arc::new(Mutex::new(Vec::new()))
}

/// An AppImage NiceGit can replace, holding the current build.
fn appimage(dir: &Path) -> PathBuf {
    let path = dir.join("NiceGit.AppImage");
    std::fs::write(&path, b"the current build").unwrap();
    inject_method(InstallMethod::AppImage(path.clone()));
    path
}

/// Opens the Help menu and chooses Check for updates. Tests make no network request, so the check
/// fails at once; the window then says so.
fn check_for_updates(harness: &mut Harness<'static, NiceGitApp>) {
    harness.get_by_label("Help").click();
    wait(harness, "the Help menu", |h| h.query_by_label_contains("Check for updates…").is_some());
    harness.get_by_label_contains("Check for updates…").click();
    wait(harness, "the check's answer", |h| h.query_by_label("Could not check for updates").is_some());
    assert!(harness.state().update_window.is_some());
}

/// Hands the window the answer a check would have found.
fn found(harness: &mut Harness<'static, NiceGitApp>, tag: &str) {
    harness.state_mut().receive_latest_release(tag);
    harness.step();
}

#[test]
fn the_help_menu_lists_updates_learning_and_feedback() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.get_by_label("Help").click();
    wait(&mut harness, "the Help menu", |h| h.query_by_label_contains("Check for updates…").is_some());
    for section in ["Updates", "Learn", "Feedback"] {
        assert!(harness.query_by_label(section).is_some(), "the menu has a {section} section");
    }
    for item in ["Keyboard shortcuts", "Take the tour", "Report a problem", "Request a feature"] {
        assert!(harness.query_by_label_contains(item).is_some(), "the menu lists {item}");
    }
    harness.get_by_label_contains("Keyboard shortcuts").click();
    settle(&mut harness);
    assert!(harness.state().show_shortcuts, "Keyboard shortcuts opens them");
}

#[test]
fn a_failed_check_can_be_tried_again_and_an_equal_version_is_up_to_date() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);
    assert!(harness.query_by_label("Try again").is_some());

    found(&mut harness, &format!("v{CURRENT_VERSION}"));
    wait(&mut harness, "up to date", |h| h.query_by_label("NiceGit is up to date.").is_some());
    assert!(harness.query_by_label(&format!("You have the latest version, {CURRENT_VERSION}.")).is_some());
    harness.get_by_label("OK").click();
    settle(&mut harness);
    assert!(harness.state().update_window.is_none(), "OK closes the window");
}

#[test]
fn automatic_download_waits_for_install_and_reuses_the_verified_file() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    let path = appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    harness.state_mut().settings.update_mode = crate::updates::UpdateMode::Download;
    found(&mut harness, "v99.1.0");
    wait(&mut harness, "download ready", |h| h.state().ready_to_install("99.1.0"));
    assert_eq!(std::fs::read(&path).unwrap(), b"the current build");
    harness.state_mut().install_on_quit().unwrap();
    assert!(harness.state().ready_to_install("99.1.0"));
    harness.get_all_by_label("Install now").last().unwrap().click();
    wait(&mut harness, "the installed update", |h| h.query_all_by_label("NiceGit 99.1.0 is installed.").next().is_some());
    assert!(harness.state().dialog.is_none(), "no confirmation was asked for");
    assert_eq!(log.lock().unwrap().len(), 1, "the release file was downloaded once");
    assert_eq!(std::fs::read(&path).unwrap(), NEW_BUILD, "the AppImage was replaced with the checked download");
    assert!(harness.query_by_label("Restart NiceGit to use it.").is_some());
    assert!(harness.query_by_label("Later").is_some());
    harness.get_all_by_label("Restart NiceGit").next().expect("a Restart button");
}

#[test]
fn a_failed_install_shows_why_and_try_again_installs_again() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    let path = appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), b"not the release", NEW_BUILD));
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    found(&mut harness, "v99.1.0");
    wait(&mut harness, "the refusal", |h| h.query_all_by_label("NiceGit 99.1.0 could not be installed").next().is_some());
    assert!(harness.query_all_by_label(CHECKSUM_MISMATCH).next().is_some(), "the window says why");
    assert_eq!(std::fs::read(&path).unwrap(), b"the current build", "the running file is untouched");
    settle(&mut harness);
    assert_eq!(log.lock().unwrap().len(), 1, "a failed install is not retried by itself");

    harness.get_by_label("Try again").click();
    wait(&mut harness, "the second attempt", |h| {
        h.state().install.is_none() && h.state().install_failure.is_some() && log.lock().unwrap().len() == 2
    });
}

#[test]
fn a_verified_update_is_applied_only_on_idle_quit() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    let path = appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    harness.state_mut().busy = Some("Fetch".into());
    found(&mut harness, "v99.1.0");
    settle(&mut harness);
    assert!(harness.query_by_label("Wait for the current action to finish.").is_some());
    assert!(log.lock().unwrap().is_empty(), "nothing is downloaded while an action runs");

    harness.state_mut().busy = None;
    wait(&mut harness, "verified", |h| h.state().ready_to_install("99.1.0"));
    harness.state_mut().busy = Some("Fetch".into());
    harness.state_mut().install_on_quit().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"the current build");
    harness.state_mut().busy = None;
    harness.state_mut().install_on_quit().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), NEW_BUILD);
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[test]
fn a_copy_that_cannot_replace_itself_offers_the_download() {
    let repo = repository();
    inject_method(InstallMethod::Homebrew);
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    found(&mut harness, "v99.1.0");
    wait(&mut harness, "the available version", |h| h.query_all_by_label("NiceGit 99.1.0 is available.").next().is_some());
    assert!(harness.state().install.is_none(), "nothing is installed");
    assert!(harness.get_all_by_label("Download").next().is_some(), "the window offers the download");
}

#[test]
fn changing_preferences_or_dismissing_the_notice_cancels_quit_installation() {
    for action in ["notify", "disable", "dismiss", "outdated"] {
        let repo = repository();
        let dir = tempfile::tempdir().unwrap();
        let path = appimage(dir.path());
        use_release(release(new_log(), NEW_BUILD, NEW_BUILD));
        let mut h = open(repo.path());
        loaded(&mut h);
        found(&mut h, "v99.1.0");
        wait(&mut h, "verified update", |h| h.state().ready_to_install("99.1.0"));
        match action {
            "notify" => h.state_mut().settings.update_mode = crate::updates::UpdateMode::Notify,
            "disable" => h.state_mut().settings.check_for_updates = false,
            "dismiss" => h.state_mut().settings.dismissed_update = Some("99.1.0".into()),
            _ => h.state_mut().receive_latest_release("v1.0.0"),
        }
        h.state_mut().install_on_quit().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"the current build");
        settle(&mut h);
        assert!(!h.state().ready_to_install("99.1.0"));
    }
}

#[test]
fn quit_rechecks_the_download_before_replacing_anything() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    let path = appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut h = open(repo.path());
    loaded(&mut h);
    found(&mut h, "v99.1.0");
    wait(&mut h, "verified update", |h| h.state().ready_to_install("99.1.0"));
    let downloaded = log.lock().unwrap()[0].1.clone();
    std::fs::write(&downloaded, b"changed after checking").unwrap();
    assert!(h.state_mut().install_on_quit().is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"the current build");
    assert!(!downloaded.exists());
}

#[test]
fn highlights_are_opt_in_after_upgrade_and_reopen_from_help() {
    let repo = repository();
    let mut h = open(repo.path());
    loaded(&mut h);
    assert!(!h.state().new_version_notice);
    h.state_mut().settings.last_seen_version = Some("1.0.0".into());
    h.state_mut().initialise_highlights();
    settle(&mut h);
    assert!(!h.state().show_whats_new);
    h.get_by_label("What’s New").click();
    settle(&mut h);
    assert!(h.state().show_whats_new);
    assert!(!h.state().new_version_notice);
    assert_eq!(h.state().settings.last_seen_version.as_deref(), Some(CURRENT_VERSION));
    h.get_by_label("Close").click();
    settle(&mut h);
    h.state_mut().initialise_highlights();
    assert!(!h.state().new_version_notice);
    h.get_by_label("Help").click();
    settle(&mut h);
    h.get_by_label_contains("What’s New").click();
    settle(&mut h);
    assert!(h.state().show_whats_new);
}

#[test]
fn the_settings_picker_selects_all_modes_and_disables_automatic_work() {
    use crate::updates::UpdateMode;
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    appimage(dir.path());
    let mut h = open(repo.path());
    loaded(&mut h);
    h.state_mut().show_settings = true;
    settle(&mut h);
    for (name, mode) in [
        ("Notify me", UpdateMode::Notify),
        ("Automatically download", UpdateMode::Download),
        ("Automatically install on quit", UpdateMode::OnQuit),
    ] {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Update preference").click();
        settle(&mut h);
        h.get_by_label(name).click();
        settle(&mut h);
        assert_eq!(h.state().settings.update_mode, mode);
    }
    h.get_by_label("Check for new versions").click();
    settle(&mut h);
    assert!(!h.state().settings.check_for_updates);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Update preference").is_none());
}

#[test]
fn a_manual_check_in_notify_mode_does_not_fetch_a_package() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut h = open(repo.path());
    loaded(&mut h);
    h.state_mut().settings.update_mode = crate::updates::UpdateMode::Notify;
    check_for_updates(&mut h);
    found(&mut h, "v99.1.0");
    settle(&mut h);
    assert!(log.lock().unwrap().is_empty());
    assert!(!h.state().downloading());
    assert!(!h.state().ready_to_install("99.1.0"));
}
