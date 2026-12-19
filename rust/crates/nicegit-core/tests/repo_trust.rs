//! Integration tests for finding a repository's own settings that make Git run programs. Reading
//! them must never run those programs.

use std::path::Path;
use std::process::Command;

use nicegit_core::client::GitClient;
use nicegit_core::repo_trust::{fingerprint, RiskySetting};
use tempfile::TempDir;

fn git(directory: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap_or_else(|error| panic!("could not run git {arguments:?}: {error}"));
    assert!(output.status.success(), "git {arguments:?} failed: {}", String::from_utf8_lossy(&output.stderr));
}

fn repository() -> TempDir {
    let dir = tempfile::tempdir().expect("create temp dir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    dir
}

fn keys(settings: &[RiskySetting]) -> Vec<&str> {
    settings.iter().map(|setting| setting.key.as_str()).collect()
}

#[test]
fn a_program_setting_is_reported_and_reading_it_does_not_run_it() {
    let dir = repository();
    let marker = dir.path().join("RAN");
    let command = format!("touch '{}'", marker.display());
    git(dir.path(), &["config", "core.fsmonitor", &command]);

    let settings = GitClient::new().risky_local_settings(dir.path()).expect("read settings");

    assert_eq!(keys(&settings), vec!["core.fsmonitor"]);
    assert_eq!(settings[0].value, command);
    assert!(settings[0].origin.contains("config"), "origin names the file: {}", settings[0].origin);
    assert!(!marker.exists(), "reading the configuration must not run core.fsmonitor");
}

#[test]
fn the_builtin_fsmonitor_is_not_reported() {
    let dir = repository();
    git(dir.path(), &["config", "core.fsmonitor", "true"]);
    let settings = GitClient::new().risky_local_settings(dir.path()).expect("read settings");
    assert!(settings.is_empty(), "{settings:?}");
}

#[test]
fn the_standard_lfs_filters_are_not_reported() {
    let dir = repository();
    git(dir.path(), &["config", "filter.lfs.clean", "git-lfs clean -- %f"]);
    git(dir.path(), &["config", "filter.lfs.smudge", "git-lfs smudge -- %f"]);
    git(dir.path(), &["config", "filter.lfs.process", "git-lfs filter-process"]);
    git(dir.path(), &["config", "filter.lfs.required", "true"]);
    let settings = GitClient::new().risky_local_settings(dir.path()).expect("read settings");
    assert!(settings.is_empty(), "{settings:?}");
}

#[test]
fn a_setting_in_an_included_file_inside_the_repository_is_reported() {
    let dir = repository();
    // A relative include path resolves against the folder of the config file, which is `.git`.
    std::fs::write(dir.path().join(".git").join("extra.cfg"), "[core]\n\tsshCommand = echo included\n").expect("write include");
    git(dir.path(), &["config", "include.path", "extra.cfg"]);

    let settings = GitClient::new().risky_local_settings(dir.path()).expect("read settings");

    assert_eq!(keys(&settings), vec!["core.sshcommand"]);
    assert_eq!(settings[0].value, "echo included");
}

#[test]
fn an_ordinary_repository_has_no_risky_settings_and_an_empty_fingerprint() {
    let dir = repository();
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "core.autocrlf", "false"]);
    let settings = GitClient::new().risky_local_settings(dir.path()).expect("read settings");
    assert!(settings.is_empty());
    assert_eq!(fingerprint(&settings), "");
}
