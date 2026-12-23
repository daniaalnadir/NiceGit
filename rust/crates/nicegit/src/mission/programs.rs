//! Finds the agent programs on this computer. Apps started from Finder get a short PATH, so the
//! lookup also asks the person's login shell, and checks the folders that installers use.
//! The lookup runs on background threads only: it can wait for a shell profile.
use super::*;
use nicegit_core::runner;
use std::{collections::HashMap, ffi::OsString, path::PathBuf};

/// The program for `kind` as found on this computer, or None when it is not installed.
/// Under test no real folder is read, so every agent counts as found.
pub fn find_agent(kind: AgentKind) -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(PathBuf::from(kind.program()))
    }
    #[cfg(not(test))]
    {
        find_in(kind, &lookup_folders(kind))
    }
}

/// The first runnable copy of `kind` in `folders`, in order.
pub(super) fn find_in(kind: AgentKind, folders: &[PathBuf]) -> Option<PathBuf> {
    folders.iter().flat_map(|folder| names(kind.program()).into_iter().map(move |name| folder.join(name))).find(|path| runnable(path))
}

/// The file names a program may have in one folder. Windows installers add `.exe` or `.cmd`.
fn names(program: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![format!("{program}.exe"), format!("{program}.cmd"), program.to_string()]
    } else {
        vec![program.to_string()]
    }
}

fn runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Every folder to search for `kind`, in order: the app's own PATH, the login shell's PATH, then
/// the folders where installers put agents.
#[cfg(not(test))]
fn lookup_folders(kind: AgentKind) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::env::split_paths(runner::search_path()).collect();
    folders.extend(login_folders());
    folders.extend(install_folders());
    if kind == AgentKind::Codex && cfg!(target_os = "macos") {
        folders.push(PathBuf::from("/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin"));
    }
    folders
}

#[cfg(not(test))]
fn install_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from)) {
        folders.extend([".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin"].into_iter().map(|sub| home.join(sub)));
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            folders.push(PathBuf::from(appdata).join("npm"));
        }
    } else {
        folders.push(PathBuf::from("/opt/homebrew/bin"));
    }
    folders
}

/// The folders on the login shell's PATH, read once. Empty under test and on Windows.
fn login_folders() -> Vec<PathBuf> {
    #[cfg(all(unix, not(test)))]
    {
        static FOLDERS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
        FOLDERS.get_or_init(|| login_shell_path().map(|path| std::env::split_paths(&path).collect()).unwrap_or_default()).clone()
    }
    #[cfg(not(all(unix, not(test))))]
    {
        Vec::new()
    }
}

/// Asks the login shell for its PATH. A profile that hangs is stopped after five seconds.
#[cfg(all(unix, not(test)))]
fn login_shell_path() -> Option<String> {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    let shell = std::env::var("SHELL").ok().filter(|shell| is_posix(shell)).unwrap_or_else(|| "/bin/sh".to_string());
    let child = Command::new(&shell)
        .args(["-l", "-c", r#"printf "%s" "$PATH""#])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pid = child.id();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    match receiver.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(output)) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).lines().rfind(|line| !line.is_empty()).map(str::to_owned)
        }
        Ok(_) => None,
        Err(_) => {
            // The shell is still running after the limit. Stop it so it cannot linger.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
            None
        }
    }
}

#[cfg(all(unix, not(test)))]
fn is_posix(shell: &str) -> bool {
    let name = Path::new(shell).file_name().and_then(|name| name.to_str()).unwrap_or("");
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "yash")
}

/// The PATH for an agent process: login-shell folders first, then the app's own search path.
pub fn agent_path() -> OsString {
    let mut folders = login_folders();
    folders.extend(std::env::split_paths(runner::search_path()));
    let mut unique: Vec<PathBuf> = Vec::new();
    for folder in folders {
        if !folder.as_os_str().is_empty() && !unique.contains(&folder) {
            unique.push(folder);
        }
    }
    std::env::join_paths(unique).unwrap_or_else(|_| runner::search_path().clone())
}

/// What the queue page knows about each agent. Lookups run on a background thread.
#[derive(Default)]
pub(super) struct Lookup {
    found: HashMap<AgentKind, Option<PathBuf>>,
    pending: Vec<(AgentKind, Task<Option<PathBuf>>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
    Unknown,
    Found,
    Missing,
}

impl Lookup {
    pub fn state(&self, kind: AgentKind) -> State {
        match self.found.get(&kind) {
            None => State::Unknown,
            Some(Some(_)) => State::Found,
            Some(None) => State::Missing,
        }
    }

    /// Starts a lookup for `kind` unless one is running. `again` forgets the earlier answer.
    pub fn request(&mut self, ctx: &egui::Context, kind: AgentKind, again: bool) {
        if self.pending.iter().any(|(pending, _)| *pending == kind) {
            return;
        }
        if again {
            self.found.remove(&kind);
        } else if self.found.contains_key(&kind) {
            return;
        }
        self.pending.push((kind, Task::spawn(ctx, move || find_agent(kind))));
    }

    /// Stores finished lookups. Call on every frame that might show the answer.
    pub fn poll(&mut self) {
        let mut waiting = Vec::new();
        for (kind, mut task) in std::mem::take(&mut self.pending) {
            match task.get().cloned() {
                Some(path) => {
                    self.found.insert(kind, path);
                }
                None => waiting.push((kind, task)),
            }
        }
        self.pending = waiting;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_found_in_a_listed_folder_only_when_runnable() {
        let folder = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let program = folder.path().join(names("codex")[0].clone());
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        assert_eq!(find_in(AgentKind::Codex, &[other.path().to_path_buf()]), None);
        // Windows has no execute bit, so there the file name alone decides.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(find_in(AgentKind::Codex, &[folder.path().to_path_buf()]), None, "a file without the execute bit is not an agent");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(find_in(AgentKind::Codex, &[other.path().to_path_buf(), folder.path().to_path_buf()]), Some(program));
        assert_eq!(find_in(AgentKind::Claude, &[folder.path().to_path_buf()]), None);
    }

    #[test]
    fn agent_path_keeps_every_folder_once() {
        let path = agent_path();
        let folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let mut seen = folders.clone();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), folders.len());
    }

    #[test]
    fn tests_treat_every_agent_as_found() {
        for kind in AgentKind::ALL {
            assert!(find_agent(kind).is_some());
        }
    }
}
