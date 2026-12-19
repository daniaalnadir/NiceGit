//! Whether NiceGit may read a repository in this run, given the programs its own Git settings name.
//!
//! Git runs a program named by a repository's local settings (such as `core.fsmonitor`) during the
//! reads NiceGit makes automatically. Before a repository is first read, the app checks those
//! settings (`nicegit_core::repo_trust`). A repository with none, or one the person has trusted
//! with these exact settings, is cleared for this run; any other waits for the person's answer.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The repositories cleared to be read in this run, by the path NiceGit opened them under.
static CLEARED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn cleared() -> MutexGuard<'static, HashSet<PathBuf>> {
    CLEARED.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether `path` may be read in this run. Each repository is checked once per run, not on every
/// refresh.
pub fn is_cleared(path: &Path) -> bool {
    cleared().contains(path)
}

/// Records that `path` may be read in this run.
pub fn mark_cleared(path: &Path) {
    cleared().insert(path.to_path_buf());
}

/// The key a trusted repository is saved under in the settings.
pub fn settings_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
