use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

use crate::command_log::Run;
use crate::models::{GitError, Result};

/// The commit identity of a NiceGit profile, given to every Git command run in one of the
/// profile's repositories as command-line configuration. It outranks the repository's and the
/// person's own settings without changing either, so commits made there carry it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileIdentity {
    pub name: String,
    pub email: String,
    /// The key commits are signed with; set, it also turns commit signing on.
    pub signing_key: Option<String>,
}

impl ProfileIdentity {
    /// The Git settings the profile sets, as configuration keys and values. A part the profile
    /// leaves empty is left out, so it stays the repository's own.
    pub fn config(&self) -> Vec<(&'static str, String)> {
        let mut pairs = Vec::new();
        if !self.name.trim().is_empty() {
            pairs.push(("user.name", self.name.trim().to_string()));
        }
        if !self.email.trim().is_empty() {
            pairs.push(("user.email", self.email.trim().to_string()));
        }
        if let Some(key) = self.signing_key.as_deref().map(str::trim).filter(|key| !key.is_empty()) {
            pairs.push(("user.signingkey", key.to_string()));
            pairs.push(("commit.gpgsign", "true".to_string()));
        }
        pairs
    }

    /// Environment variables that give a shell the profile's settings: `GIT_CONFIG_COUNT` pairs
    /// for every Git command started there, as NiceGit's own commands get.
    pub fn shell_environment(&self) -> Vec<(String, String)> {
        let pairs = self.config();
        let mut variables = vec![("GIT_CONFIG_COUNT".to_string(), pairs.len().to_string())];
        for (index, (key, value)) in pairs.into_iter().enumerate() {
            variables.push((format!("GIT_CONFIG_KEY_{index}"), key.to_string()));
            variables.push((format!("GIT_CONFIG_VALUE_{index}"), value));
        }
        variables
    }
}

/// Repository folders and the profile identity commands in them use: each entry holds the
/// folder it was given for, the form it is matched in, and the identity.
static PROFILE_IDENTITIES: RwLock<Vec<(PathBuf, PathBuf, ProfileIdentity)>> = RwLock::new(Vec::new());

/// Replaces the identities given earlier for `previous` folders with `folders`. A command run in a
/// listed folder, or in a folder inside one, uses that identity; the most specific folder wins.
/// Folders others listed are left alone, so each caller changes only its own.
pub fn replace_profile_identities(previous: &[PathBuf], folders: Vec<(PathBuf, ProfileIdentity)>) {
    let mut entries = PROFILE_IDENTITIES.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    entries.retain(|(given, _, _)| !previous.contains(given));
    for (folder, identity) in folders {
        if identity.config().is_empty() {
            continue;
        }
        // Folders are matched as given and as the file system resolves them, since commands can
        // run in either form, such as /var and /private/var on macOS.
        if let Ok(resolved) = folder.canonicalize() {
            if resolved != folder {
                entries.push((folder.clone(), resolved, identity.clone()));
            }
        }
        entries.push((folder.clone(), folder, identity));
    }
}

/// The profile identity for a command run in `directory`, if it is inside a profile's folder.
pub fn profile_identity_for(directory: &Path) -> Option<ProfileIdentity> {
    let entries = PROFILE_IDENTITIES.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    if entries.is_empty() {
        return None;
    }
    let find = |directory: &Path| {
        entries
            .iter()
            .filter(|(_, folder, _)| directory.starts_with(folder))
            .max_by_key(|(_, folder, _)| folder.components().count())
            .map(|(_, _, identity)| identity.clone())
    };
    find(directory).or_else(|| directory.canonicalize().ok().and_then(|resolved| find(&resolved)))
}

/// Commands that receive user-selected paths. Literal pathspecs stop a filename containing
/// glob characters from selecting other files. `stash` is excluded because it runs Git
/// internally with its own pathspecs, and `check-ignore` rejects literal pathspec magic.
const LITERAL_PATHSPEC_COMMANDS: &[&str] = &[
    "add",
    "clean",
    "diff",
    "show",
    "diff-tree",
    "restore",
    "rm",
    "checkout",
    "ls-files",
    "ls-tree",
    "log",
    "status",
    "difftool",
    "mergetool",
];

/// Inherited variables that would redirect Git to another repository or override options
/// NiceGit passes explicitly. `GIT_DIFF_OPTS` overrides requested diff context.
const REMOVED_VARIABLES: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_DIFF_OPTS",
];

pub fn is_removed_variable(key: &str) -> bool {
    REMOVED_VARIABLES.contains(&key) || key.starts_with("GIT_CONFIG_KEY_") || key.starts_with("GIT_CONFIG_VALUE_")
}

/// Options for a single Git invocation.
#[derive(Clone, Debug, Default)]
pub struct RunOptions<'a> {
    /// Exit statuses treated as success; empty means only 0.
    pub accepted: &'a [i32],
    /// Let `git status` refresh the index, as it normally would. Only deliberate loads use
    /// this: an index rewritten on every automatic refresh contends with the user's commands.
    pub status_updates_index: bool,
    pub env: &'a [(&'a str, &'a str)],
}

/// The search path used for Git and the programs it starts (credential helpers, hooks). Apps
/// launched from a desktop often inherit a minimal PATH, so common install locations are added.
pub fn search_path() -> &'static OsString {
    static PATH: OsLockCell = OsLockCell::new();
    PATH.get_or_init(|| {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let mut directories: Vec<PathBuf> = Vec::new();
        if cfg!(target_os = "macos") {
            directories.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        directories.extend(std::env::split_paths(&inherited));
        if cfg!(windows) {
            for base in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
                if let Some(root) = std::env::var_os(base) {
                    let root = PathBuf::from(root);
                    directories.push(root.join("Git").join("cmd"));
                    directories.push(root.join("Programs").join("Git").join("cmd"));
                }
            }
        } else {
            directories.extend(["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
        }
        let mut unique: Vec<PathBuf> = Vec::new();
        for directory in directories {
            if !directory.as_os_str().is_empty() && !unique.contains(&directory) {
                unique.push(directory);
            }
        }
        std::env::join_paths(unique).unwrap_or(inherited)
    })
}

type OsLockCell = OnceLock<OsString>;

/// The first executable `git` on the search path. Found once; a missing Git is looked for
/// again next time, so installing it while NiceGit runs still works.
pub fn git_executable() -> Option<PathBuf> {
    static FOUND: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(path) = found.as_ref() {
        return Some(path.clone());
    }
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let path = std::env::split_paths(search_path()).map(|directory| directory.join(name)).find(|candidate| is_executable(candidate))?;
    *found = Some(path.clone());
    Some(path)
}

/// Whether `path` is a file Git would run as a hook or program.
pub(crate) fn is_executable(path: &Path) -> bool {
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

fn describe(arguments: &[&str]) -> String {
    format!("git {}", arguments.join(" "))
}

/// Runs Git with NiceGit's environment and returns its raw standard output.
pub fn run_bytes(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<Vec<u8>> {
    let output = output_of(arguments, directory, options)?;
    let status = output.status.code().unwrap_or(-1);
    let accepted = if options.accepted.is_empty() { &[0][..] } else { options.accepted };
    if !accepted.contains(&status) {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let message = if message.is_empty() { format!("Exited with status {status}.") } else { message };
        return Err(GitError::failed(describe(arguments), message));
    }
    Ok(output.stdout)
}

/// Runs Git with `input` on its standard input, for commands that read their instructions from it,
/// such as `update-ref --stdin`. Returns the standard output as text.
pub fn run_with_input(arguments: &[&str], directory: &Path, options: &RunOptions, input: &[u8]) -> Result<String> {
    use std::io::Write;
    let mut command = configured_command(arguments, directory, options)?;
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| GitError::failed(describe(arguments), error.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Git may stop reading early when it refuses the input; its exit status says why.
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output().map_err(|error| GitError::failed(describe(arguments), error.to_string()))?;
    let status = output.status.code().unwrap_or(-1);
    if status != 0 {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let message = if message.is_empty() { format!("Exited with status {status}.") } else { message };
        return Err(GitError::failed(describe(arguments), message));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs Git and returns its standard output followed by its standard error, whatever the exit
/// status. Unlike `run`, a failing exit is not an error: for commands such as `verify-tag`, whose
/// result is in the report even when Git exits non-zero.
pub fn run_reporting(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<String> {
    let output = output_of(arguments, directory, options)?;
    Ok(format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

/// Starts Git with NiceGit's environment and waits for it to finish. The command is recorded in
/// the command log, whether or not it started.
fn output_of(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<Output> {
    let run = Run::start(arguments, directory, options.env);
    let mut command = match configured_command(arguments, directory, options) {
        Ok(command) => command,
        Err(error) => {
            run.finish(None, 0, error.to_string().as_bytes());
            return Err(error);
        }
    };
    // `output` reads both pipes while waiting, so a large output cannot block Git, and it waits
    // on the process itself rather than polling.
    match command.output() {
        Ok(output) => {
            run.finish(output.status.code(), output.stdout.len(), &output.stderr);
            Ok(output)
        }
        Err(error) => {
            let message = error.to_string();
            run.finish(None, 0, message.as_bytes());
            Err(GitError::failed(describe(arguments), message))
        }
    }
}

/// Starts Git with NiceGit's environment without waiting for it, and with no standard streams. The
/// caller must wait for the child, or it is left unreaped. For tools that open a window, such as
/// `git difftool`, which must not hold up the caller. The returned run is recorded in the command
/// log once the caller reports the child's exit with `Run::finish_status`.
pub fn spawn(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<(Child, Run)> {
    let run = Run::start(arguments, directory, options.env);
    let mut command = configured_command(arguments, directory, options)?;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let child = command.spawn().map_err(|error| GitError::failed(describe(arguments), error.to_string()))?;
    Ok((child, run))
}

/// Starts Git with its standard output and error piped, for output that is read as it arrives. The
/// caller must read the output to its end and then wait for the child, and then finish the returned
/// run with the exit status. Streamed output is not counted in the command log.
pub fn spawn_piped(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<(Child, Run)> {
    let run = Run::start(arguments, directory, options.env);
    let mut command = configured_command(arguments, directory, options)?;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = command.spawn().map_err(|error| GitError::failed(describe(arguments), error.to_string()))?;
    Ok((child, run))
}

/// A Git command with NiceGit's environment: inherited repository variables removed, prompts and
/// editors disabled, optional index locks skipped, and literal pathspecs for path commands.
fn configured_command(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<Command> {
    let git = git_executable().ok_or(GitError::GitNotFound)?;
    let mut command = Command::new(git);
    command.args(arguments).current_dir(directory).stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(is_removed_variable) {
            command.env_remove(&key);
        }
    }
    command.env("PATH", search_path());
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_EDITOR", "true");
    command.env("GIT_SEQUENCE_EDITOR", "true");
    if !(options.status_updates_index && arguments.first() == Some(&"status")) {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    if arguments.first().is_some_and(|first| LITERAL_PATHSPEC_COMMANDS.contains(first)) {
        command.env("GIT_LITERAL_PATHSPECS", "1");
    }
    for (key, value) in options.env {
        command.env(OsStr::new(key), OsStr::new(value));
    }
    // A `log.showSignature` setting makes `git log` and `git show` print and check every commit's
    // signature, which NiceGit's parsers do not expect and which stops Git outright when a broken
    // signing setting, such as an empty `gpg.format`, meets a signed commit. NiceGit checks
    // signatures itself, so the setting is turned off after any configuration the command passes.
    let passed = options.env.iter().rev().find(|(key, _)| *key == "GIT_CONFIG_COUNT").and_then(|(_, count)| count.parse::<usize>().ok());
    let mut index = passed.unwrap_or(0);
    // In a profile's repository, the profile's name and email author and commit.
    if let Some(identity) = profile_identity_for(directory) {
        // Inherited variables would set the commit's author or committer over the profile.
        let removed: &[&str] = &["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"];
        let pairs = identity.config();
        for (key, value) in pairs {
            let variables = match key {
                "user.name" => &removed[..2],
                "user.email" => &removed[2..],
                _ => &[][..],
            };
            for variable in variables {
                command.env_remove(variable);
            }
            command.env(format!("GIT_CONFIG_KEY_{index}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
            index += 1;
        }
    }
    command.env(format!("GIT_CONFIG_KEY_{index}"), "log.showSignature");
    command.env(format!("GIT_CONFIG_VALUE_{index}"), "false");
    command.env("GIT_CONFIG_COUNT", (index + 1).to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without this, every Git command flashes a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
}

pub fn run(arguments: &[&str], directory: &Path, options: &RunOptions) -> Result<String> {
    let bytes = run_bytes(arguments, directory, options)?;
    Ok(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// How many Git processes a refresh starts at once. Starting every process together makes
/// each slower; a few at a time finishes sooner.
pub fn concurrent_limit() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (cores / 2).clamp(2, 6)
}

/// Runs independent read-only commands at the same time and returns their results in order.
/// An empty command is skipped and yields an empty string.
pub fn run_concurrently(commands: &[Vec<String>], directory: &Path, options: &RunOptions) -> Vec<Result<String>> {
    let results: Mutex<HashMap<usize, Result<String>>> = Mutex::new(HashMap::new());
    let next = AtomicUsize::new(0);
    let workers = concurrent_limit().min(commands.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                let Some(command) = commands.get(index) else { break };
                let result = if command.is_empty() {
                    Ok(String::new())
                } else {
                    let arguments: Vec<&str> = command.iter().map(String::as_str).collect();
                    run(&arguments, directory, options)
                };
                results.lock().unwrap_or_else(|p| p.into_inner()).insert(index, result);
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|p| p.into_inner());
    (0..commands.len()).map(|index| results.remove(&index).unwrap_or_else(|| Ok(String::new()))).collect()
}

/// Removes only Git's final line terminator; paths may legitimately end in whitespace.
pub fn strip_line_terminator(mut value: String) -> String {
    if value.ends_with('\n') {
        value.pop();
        if cfg!(windows) && value.ends_with('\r') {
            value.pop();
        }
    }
    value
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    fn git(arguments: &[&str], directory: &Path) -> String {
        run(arguments, directory, &RunOptions::default()).unwrap()
    }

    #[test]
    fn commits_in_a_profile_folder_use_the_profile_identity_until_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&["init", "-q"], &root);
        git(&["config", "user.name", "Own Name"], &root);
        git(&["config", "user.email", "own@example.com"], &root);
        let identity = ProfileIdentity { name: "Work Name".into(), email: "work@example.com".into(), signing_key: None };
        replace_profile_identities(&[], vec![(root.clone(), identity.clone())]);

        // Inside a subfolder too, and Git's own reads see it.
        std::fs::create_dir(root.join("sub")).unwrap();
        assert_eq!(profile_identity_for(&root.join("sub")), Some(identity));
        assert_eq!(git(&["config", "user.email"], &root).trim(), "work@example.com");
        git(&["commit", "-q", "--allow-empty", "-m", "first"], &root);
        assert_eq!(
            git(&["log", "-1", "--format=%an <%ae> %cn <%ce>"], &root).trim(),
            "Work Name <work@example.com> Work Name <work@example.com>"
        );
        assert_eq!(git(&["config", "--local", "user.email"], &root).trim(), "own@example.com", "the repository's settings are unchanged");

        replace_profile_identities(std::slice::from_ref(&root), Vec::new());
        assert_eq!(profile_identity_for(&root), None);
        git(&["commit", "-q", "--allow-empty", "-m", "second"], &root);
        assert_eq!(git(&["log", "-1", "--format=%an <%ae>"], &root).trim(), "Own Name <own@example.com>");
    }

    #[test]
    fn a_profile_signing_key_turns_signing_on_and_a_shell_gets_the_same_settings() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&["init", "-q"], &root);
        git(&["config", "user.name", "Own Name"], &root);
        git(&["config", "user.email", "own@example.com"], &root);
        let identity = ProfileIdentity { name: "Work Name".into(), email: "work@example.com".into(), signing_key: Some("ABC123".into()) };
        replace_profile_identities(&[], vec![(root.clone(), identity.clone())]);
        assert_eq!(git(&["config", "user.signingkey"], &root).trim(), "ABC123");
        assert_eq!(git(&["config", "commit.gpgsign"], &root).trim(), "true");
        replace_profile_identities(std::slice::from_ref(&root), Vec::new());

        // A shell with the profile's environment, as the built-in terminal starts, commits as the
        // profile. Signing is left out here: the test has no key to sign with.
        let unsigned = ProfileIdentity { signing_key: None, ..identity };
        let status = Command::new(git_executable().unwrap())
            .args(["commit", "-q", "--allow-empty", "-m", "from the shell"])
            .current_dir(&root)
            .envs(unsigned.shell_environment())
            .env_remove("GIT_AUTHOR_NAME")
            .env_remove("GIT_AUTHOR_EMAIL")
            .env_remove("GIT_COMMITTER_NAME")
            .env_remove("GIT_COMMITTER_EMAIL")
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(git(&["log", "-1", "--format=%an <%ae>"], &root).trim(), "Work Name <work@example.com>");
    }
}
