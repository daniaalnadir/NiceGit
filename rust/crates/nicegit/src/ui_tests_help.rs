//! Interface tests for the Help menu and its Check for updates window, which installs a newer
//! version by itself. Nothing reaches the network: the check's answer is handed in, the install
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
fn a_newer_version_installs_by_itself_without_a_confirmation_and_offers_a_restart() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    let path = appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    found(&mut harness, "v99.1.0");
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
fn an_update_waits_for_the_current_action_then_installs() {
    let repo = repository();
    let dir = tempfile::tempdir().unwrap();
    appimage(dir.path());
    let log = new_log();
    use_release(release(log.clone(), NEW_BUILD, NEW_BUILD));
    let mut harness = open(repo.path());
    loaded(&mut harness);
    check_for_updates(&mut harness);

    harness.state_mut().busy = Some("Fetch".into());
    found(&mut harness, "v99.1.0");
    settle(&mut harness);
    assert!(harness.query_by_label("NiceGit will install it once the current action finishes.").is_some());
    assert!(log.lock().unwrap().is_empty(), "nothing is downloaded while an action runs");

    harness.state_mut().busy = None;
    wait(&mut harness, "the installed update", |h| h.query_all_by_label("NiceGit 99.1.0 is installed.").next().is_some());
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
