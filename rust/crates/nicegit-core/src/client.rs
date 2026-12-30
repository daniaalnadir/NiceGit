use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::diff::DiffRequest;
use crate::merge_preview::MergeOutcome;
use crate::models::*;
use crate::parsers::*;
use crate::rebase::edit_stop_in;
use crate::runner::{self, RunOptions};

const CHANGED_SINCE_SELECTED: &str = "This file changed since it was selected. Refresh and review it again.";
const CHECKOUT_CHANGED: &str = "The current checkout changed since this action was selected. Refresh and review it again.";
const BRANCH_CHANGED: &str = "This branch changed since it was selected. Refresh and review it again.";
/// The largest `commit.template` file read. A commit message is never this long.
const COMMIT_TEMPLATE_LIMIT: u64 = 64 * 1024;
/// How many paths a staging command must name before their contents go into one pack (see
/// `run_adding_many`). Below this, the usual loose objects are as quick and no small pack is made.
const MANY_FILES: usize = 50;

/// How `GitClient::pull` brings the upstream's commits into the current branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullStrategy {
    /// Moves the branch forward only. A branch that has diverged from its upstream is refused.
    FastForwardOnly,
    /// Merges the upstream in, with a merge commit when the branches have diverged.
    Merge,
    /// Replays the branch's own commits onto the upstream.
    Rebase,
}

/// The strategy `git pull` would use, from the values of `branch.<name>.rebase`, `pull.rebase`,
/// and `pull.ff` (each `None` when unset). `pull.ff=only` wins, as it does in Git. A rebase
/// setting, the branch's own first, chooses rebase or merge. With nothing set, the pull only
/// fast-forwards, as NiceGit always has.
pub fn pull_strategy_from_config(branch_rebase: Option<&str>, pull_rebase: Option<&str>, pull_ff: Option<&str>) -> PullStrategy {
    if pull_ff.is_some_and(|ff| ff.trim().eq_ignore_ascii_case("only")) {
        return PullStrategy::FastForwardOnly;
    }
    match branch_rebase.or(pull_rebase).and_then(rebase_setting_rebases) {
        Some(true) => PullStrategy::Rebase,
        Some(false) => PullStrategy::Merge,
        None if pull_ff.is_some() => PullStrategy::Merge,
        None => PullStrategy::FastForwardOnly,
    }
}

/// Whether a `rebase` config value rebases (`Some(true)`) or merges (`Some(false)`); `None` when
/// the value is not one Git accepts.
fn rebase_setting_rebases(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "merges" | "m" | "interactive" | "i" | "preserve" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// What `GitClient::clone_repository_with_options` asks Git for beyond a full clone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloneOptions {
    /// Only this many of the newest commits on each branch (`--depth`). `None` keeps the full history.
    pub depth: Option<u32>,
    /// Downloads file contents only when they are needed (`--filter=blob:none`).
    pub blobless: bool,
    /// The folders the checkout is limited to (`--sparse`, then `sparse-checkout set --cone`).
    /// Empty checks out every folder.
    pub sparse_folders: Vec<String>,
}

/// Whether a checkout is shallow, whether sparse checkout limits its folders, and whether the
/// repository is bare (it has no working files, so there is nothing to snapshot).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepositoryShape {
    pub bare: bool,
    pub shallow: bool,
    pub sparse: bool,
}

/// Why a folder cannot be checked out alone, or `None` when it can. A folder is relative to the
/// repository root and has no `..` part, a leading slash or backslash, or a drive or colon.
pub fn sparse_folder_problem(folder: &str) -> Option<&'static str> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Some("A folder line is empty. Remove it, or type a folder name.");
    }
    if folder.starts_with(['/', '\\']) || folder.contains(':') {
        return Some("Folders must be relative to the repository, such as src/app.");
    }
    if folder.split(['/', '\\']).any(|part| part == "..") {
        return Some("Folders cannot contain \"..\".");
    }
    None
}

/// The address a clone reads `source` from. A plain local folder becomes a `file://` address,
/// since Git ignores `--depth` and `--filter` for local paths. Anything else, including a path
/// that is not an existing folder, is returned unchanged for Git to judge.
fn clone_source(source: &str, parent: &Path) -> String {
    if !is_local_path(source) {
        return source.to_string();
    }
    // Git runs the clone in the destination's parent, so a relative path is read from there.
    let path = parent.join(source);
    if path.is_dir() {
        file_address(&path)
    } else {
        source.to_string()
    }
}

/// Whether `source` names a local path rather than a URL or an scp-like `host:path` address.
/// A Windows drive letter, as in `C:\repo`, is a local path.
fn is_local_path(source: &str) -> bool {
    if source.is_empty() || source.contains("://") {
        return false;
    }
    match source.find(':') {
        None => true,
        Some(colon) => {
            let before = &source[..colon];
            before.contains(['/', '\\']) || (colon == 1 && before.as_bytes()[0].is_ascii_alphabetic())
        }
    }
}

/// `path` as a `file://` address with its unusual characters percent-encoded. Windows drives
/// become `file:///C:/...`.
fn file_address(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() };
    let mut address = String::from("file://");
    if !text.starts_with('/') {
        address.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            address.push(byte as char);
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// What a force push would change on the remote, from `GitClient::force_push_preview`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForcePushPreview {
    /// The remote-tracking branch's tip: the commit the lease expects the remote to still have.
    pub remote_tip: String,
    /// Commits on the remote that the branch lacks, newest first, at most 50 of them.
    pub removed: Vec<Commit>,
    /// How many commits on the remote the branch lacks, which a force push would remove.
    pub removed_count: usize,
    /// How many commits the branch has that the remote lacks.
    pub added_count: usize,
}

/// Whether the status left after `git stash push` holds only what `options` intentionally keeps.
/// Untracked files can remain only without `include_untracked`, and only if they were untracked
/// before. With `keep_index`, a staged entry can remain only if its staged side is unchanged and
/// its working-tree side is clean. Anything else, such as a dirty submodule, is unexpected.
fn stash_left_expected(before: &[StatusEntry], after: &[StatusEntry], options: StashOptions) -> bool {
    after.iter().all(|entry| {
        if entry.kind == StatusKind::Untracked {
            return !options.include_untracked && before.iter().any(|old| old.kind == StatusKind::Untracked && old.path == entry.path);
        }
        options.keep_index
            && entry.work_tree_status == ' '
            && before
                .iter()
                .any(|old| old.index_status == entry.index_status && old.path == entry.path && old.original_path == entry.original_path)
    })
}

/// Why a staged-only stash must not run, or `None` when it may. Git cannot take only the staged
/// part of a file that also has unstaged changes: it fails and can leave a stash behind. So such a
/// file is refused before Git runs, and so is a stash with nothing staged.
fn staged_only_refusal(status: &[StatusEntry]) -> Option<String> {
    if status.iter().any(|entry| entry.kind == StatusKind::Conflicted) {
        return Some("Resolve the conflicted files before stashing.".to_string());
    }
    if let Some(entry) =
        status.iter().find(|entry| entry.kind != StatusKind::Untracked && entry.index_status != ' ' && entry.work_tree_status != ' ')
    {
        return Some(format!(
            "“{}” has staged and unstaged changes. Git cannot stash only its staged part, so stage or unstage the rest of it first.",
            entry.path
        ));
    }
    if !status.iter().any(|entry| entry.kind != StatusKind::Untracked && entry.index_status != ' ') {
        return Some("There are no staged changes to stash.".to_string());
    }
    None
}

/// Whether the status after `git stash push --staged` is what that leaves: nothing staged, and
/// the unstaged and untracked entries exactly as they were before.
fn staged_stash_left_expected(before: &[StatusEntry], after: &[StatusEntry]) -> bool {
    let unstaged = |entries: &[StatusEntry]| {
        let mut signatures: Vec<(String, Option<String>, char, bool)> = entries
            .iter()
            .filter(|entry| entry.work_tree_status != ' ' || entry.kind == StatusKind::Untracked)
            .map(|entry| (entry.path.clone(), entry.original_path.clone(), entry.work_tree_status, entry.kind == StatusKind::Untracked))
            .collect();
        signatures.sort();
        signatures
    };
    after.iter().all(|entry| entry.kind == StatusKind::Untracked || entry.index_status == ' ') && unstaged(before) == unstaged(after)
}

/// The reason in a Git command's error, without the wrapper that names the command.
fn command_reason(error: GitError) -> String {
    match error {
        GitError::CommandFailed { message, .. } => message,
        other => other.to_string(),
    }
}

/// The error for a rename that stopped at `step`. The stash list may then hold an extra entry,
/// so the message asks for Stashes to be checked.
fn rename_failed(error: GitError, step: &str) -> GitError {
    GitError::failed(
        "rename stash",
        format!("Git could not rename the stash while {step}. Check Stashes before continuing. {}", command_reason(error)),
    )
}

/// Whether `value` is a full object ID, as Git prints them: 40 hex digits, or 64 for SHA-256.
fn is_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The `log` options that match the filter's author as plain text, without regard to case. The
/// author is a limiting pattern, so `--fixed-strings` keeps characters such as `.` literal.
fn author_arguments(filter: &HistoryFilter) -> Vec<String> {
    match filter.author_text() {
        Some(author) => vec!["--regexp-ignore-case".to_string(), "--fixed-strings".to_string(), format!("--author={author}")],
        None => Vec::new(),
    }
}

/// Escapes the characters `--exclude` reads as glob syntax, so a ref name matches only itself.
/// Git refuses these characters in ref names, so this only guards against a future change.
fn glob_escape(reference: &str) -> String {
    let mut escaped = String::with_capacity(reference.len());
    for character in reference.chars() {
        if matches!(character, '\\' | '*' | '?' | '[') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// Refuses an archive folder name that is not a single safe path component. The name becomes
/// the top folder of the archive, so it must not add directories, climb out of the archive, or
/// read as an option.
fn validate_archive_prefix(prefix: &str) -> Result<()> {
    let safe = !prefix.is_empty()
        && prefix != "."
        && !prefix.contains("..")
        && !prefix.starts_with('-')
        && !prefix.chars().any(|c| matches!(c, '/' | '\\' | '\0') || c.is_control());
    if safe {
        Ok(())
    } else {
        Err(GitError::failed("archive", "The archive folder name must be a single name without slashes, \"..\", or a leading dash."))
    }
}

/// How a new repository is made by `GitClient::create_repository`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewRepository {
    /// The first branch's name, which must be a valid branch name.
    pub initial_branch: String,
    /// Whether to add a README.md named after the folder. An existing README is kept as it is.
    pub readme: bool,
    /// Whether to commit as "Initial commit": the README when there is one, else an empty commit.
    pub first_commit: bool,
}

/// Writes `# <folder name>` to `readme` unless a file or link already has that name.
fn write_readme(readme: &Path, directory: &Path) -> Result<()> {
    // `symlink_metadata` also sees a dangling link, which writing through would create its target.
    if std::fs::symlink_metadata(readme).is_ok() {
        return Ok(());
    }
    let name = directory.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "Repository".into());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(readme)
        .map_err(|error| GitError::failed("create repository", error.to_string()))?;
    file.write_all(format!("# {name}\n").as_bytes()).map_err(|error| GitError::failed("create repository", error.to_string()))
}

/// The error for a step that failed after the repository was already created, so the message
/// says the repository exists. Git's own words are kept, so a missing identity is still recognized.
fn created_but(step: &str, error: GitError) -> GitError {
    let reason = match error {
        GitError::CommandFailed { message, .. } => message,
        other => other.to_string(),
    };
    GitError::failed("create repository", format!("The repository was created, but {step}: {reason}"))
}

/// Runs Git commands for one or more repositories. Every method takes the checkout it acts on,
/// and every action that changes files or refs first confirms the checkout it was chosen for.
#[derive(Clone, Debug, Default)]
pub struct GitClient {
    /// Let `git status` refresh the index. Only deliberate loads (opening, explicit refresh)
    /// set this; automatic refreshes leave the index untouched.
    pub status_updates_index: bool,
}

/// Full details of one commit, for the inspector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub author_date: String,
    pub committer: String,
    pub committer_date: String,
    /// The commit's notes as `git show` displays them under the default notes ref (`core.notesRef`
    /// and `notes.displayRef` are respected), trimmed; empty when there are none.
    pub notes: String,
    pub message: String,
}

/// The repository's signing setup, read once per load for the commit box's Sign toggle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigningSetup {
    /// Whether a signing key, a `gpg.format`, or `commit.gpgSign` is set, so commits can be signed.
    pub configured: bool,
    /// Whether `commit.gpgSign` signs commits unless a commit says otherwise.
    pub sign_by_default: bool,
}

/// A selected file's change, as the action that was chosen for it last saw it.
pub type Selected<'a> = &'a StatusEntry;

impl GitClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn deliberate() -> Self {
        Self { status_updates_index: true }
    }

    pub(crate) fn options(&self) -> RunOptions<'static> {
        RunOptions { accepted: &[], status_updates_index: self.status_updates_index, env: &[] }
    }

    pub fn run(&self, arguments: &[&str], directory: &Path) -> Result<String> {
        runner::run(arguments, directory, &self.options())
    }

    /// Runs a commit command with Git's automatic housekeeping off (`maintenance.auto=false`), so
    /// the person does not wait for it; `run_due_maintenance` runs it once the commit is shown.
    pub(crate) fn run_commit(&self, arguments: &[&str], directory: &Path) -> Result<String> {
        const NO_AUTO_MAINTENANCE: &[(&str, &str)] =
            &[("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", "maintenance.auto"), ("GIT_CONFIG_VALUE_0", "false")];
        runner::run(arguments, directory, &RunOptions { env: NO_AUTO_MAINTENANCE, ..self.options() })
    }

    /// Writes the staged tree's objects and caches them in the index, so the next commit does not
    /// build them while the person waits. A commit of thousands of files spends most of its time
    /// there. Git updates the cache under the index lock, and an unmerged index or any other
    /// failure only means the commit builds the tree itself, so the result is ignored.
    pub fn prepare_commit_tree(&self, directory: &Path) {
        let _ = runner::run(&["write-tree"], directory, &GitClient::deliberate().options());
    }

    /// Runs the housekeeping Git skips during NiceGit's commits (`maintenance.auto=false`), once
    /// the commit has been shown. Git decides whether anything is due; usually nothing is.
    pub fn run_due_maintenance(&self, directory: &Path) {
        let _ = runner::run(&["maintenance", "run", "--auto", "--quiet"], directory, &GitClient::deliberate().options());
    }

    pub(crate) fn run_accepting(&self, arguments: &[&str], directory: &Path, accepted: &[i32]) -> Result<String> {
        runner::run(arguments, directory, &RunOptions { accepted, ..self.options() })
    }

    /// Runs Git with `input` on its standard input (see `runner::run_with_input`).
    pub(crate) fn run_with_input(&self, arguments: &[&str], directory: &Path, input: &[u8]) -> Result<String> {
        runner::run_with_input(arguments, directory, &self.options(), input)
    }

    pub(crate) fn run_trimmed(&self, arguments: &[&str], directory: &Path) -> Result<String> {
        Ok(self.run(arguments, directory)?.trim().to_string())
    }

    pub(crate) fn try_trimmed(&self, arguments: &[&str], directory: &Path) -> Option<String> {
        self.run_trimmed(arguments, directory).ok().filter(|value| !value.is_empty())
    }

    // MARK: Repository

    pub fn git_version(&self) -> Result<String> {
        self.run_trimmed(&["--version"], &std::env::temp_dir())
    }

    pub fn repository_root(&self, directory: &Path) -> Result<PathBuf> {
        let output = runner::strip_line_terminator(self.run(&["rev-parse", "--show-toplevel"], directory)?);
        Ok(PathBuf::from(output))
    }

    /// The first branch's name a new repository gets unless one is chosen: Git's `init.defaultBranch`, else `main`.
    pub fn default_initial_branch(&self) -> String {
        self.try_trimmed(&["config", "--get", "init.defaultBranch"], &std::env::temp_dir()).unwrap_or_else(|| "main".to_string())
    }

    /// Makes an empty repository with Git's default first branch, and no README or commit.
    pub fn initialize(&self, directory: &Path) -> Result<()> {
        let initial_branch = self.default_initial_branch();
        self.create_repository(directory, &NewRepository { initial_branch, readme: false, first_commit: false })
    }

    /// Makes a repository in `directory`, creating the folder if needed. Refuses a folder that is
    /// already in a repository, so it is never silently reinitialized, and checks the branch name
    /// before anything is created. A failure after the repository exists says so in its message.
    pub fn create_repository(&self, directory: &Path, options: &NewRepository) -> Result<()> {
        // A folder that does not exist yet cannot be asked about, so its nearest existing parent is.
        let existing = directory.ancestors().find(|path| path.is_dir()).unwrap_or(Path::new("."));
        let inside = self.try_trimmed(&["rev-parse", "--is-inside-work-tree"], existing).as_deref() == Some("true");
        if inside || directory.join(".git").exists() {
            return Err(GitError::failed("create repository", "This folder is already in a Git repository. Open it instead."));
        }
        let branch = options.initial_branch.trim();
        if branch.is_empty() {
            return Err(GitError::EmptyBranchName);
        }
        self.run(&["check-ref-format", "--branch", branch], existing)?;
        std::fs::create_dir_all(directory).map_err(|error| GitError::failed("create repository", error.to_string()))?;
        self.run(&["init", &format!("--initial-branch={branch}"), "--", "."], directory)?;
        if options.readme {
            write_readme(&directory.join("README.md"), directory).map_err(|error| created_but("its README could not be written", error))?;
        }
        if options.first_commit {
            let committed = if options.readme {
                self.run(&["add", "--", "README.md"], directory).and_then(|_| self.run(&["commit", "-m", "Initial commit"], directory))
            } else {
                self.run(&["commit", "--allow-empty", "-m", "Initial commit"], directory)
            };
            committed.map_err(|error| created_but("the first commit could not be made", error))?;
        }
        Ok(())
    }

    pub fn clone_repository(&self, source: &str, destination: &Path) -> Result<()> {
        self.clone_repository_with_options(source, destination, &CloneOptions::default())
    }

    /// Clones `source` into `destination` with the history, file contents, and folders `options`
    /// choose. The defaults run exactly the plain clone. Folders are checked before Git runs. When
    /// the clone succeeds but limiting the folders fails, the error says the clone itself worked.
    pub fn clone_repository_with_options(&self, source: &str, destination: &Path, options: &CloneOptions) -> Result<()> {
        if options.depth == Some(0) {
            return Err(GitError::failed("clone", "The number of commits must be at least 1."));
        }
        if let Some(problem) = options.sparse_folders.iter().find_map(|folder| sparse_folder_problem(folder)) {
            return Err(GitError::failed("clone", problem));
        }
        let parent = destination.parent().ok_or_else(|| GitError::failed("clone", "Choose a folder inside another folder."))?;
        // Git ignores --depth and --filter for a plain local path, so such a path becomes a file:// address.
        let limited = options.depth.is_some() || options.blobless;
        let source = if limited { clone_source(source, parent) } else { source.to_string() };
        let depth = options.depth.map(|depth| depth.to_string());
        let destination_text = destination.to_string_lossy().into_owned();
        let mut arguments = vec!["clone"];
        if let Some(depth) = depth.as_deref() {
            arguments.extend(["--depth", depth, "--no-single-branch"]);
        }
        if options.blobless {
            arguments.push("--filter=blob:none");
        }
        let sparse = !options.sparse_folders.is_empty();
        if sparse {
            arguments.push("--sparse");
        }
        arguments.extend(["--", source.as_str(), destination_text.as_str()]);
        self.run(&arguments, parent)?;
        if sparse {
            let mut set = vec!["sparse-checkout", "set", "--cone", "--"];
            set.extend(options.sparse_folders.iter().map(String::as_str));
            if let Err(error) = self.run(&set, destination) {
                return Err(GitError::failed(
                    "clone",
                    format!("The repository was cloned, but limiting it to the chosen folders failed, so it has every folder: {error}"),
                ));
            }
        }
        Ok(())
    }

    /// Whether a checkout is shallow, and whether its folders are limited by sparse checkout.
    /// Each reads as `false` when Git cannot say.
    ///
    /// With the checkout's Git directory known (as a snapshot has it), this is file checks: Git
    /// keeps a `shallow` file in the common Git directory of a shallow repository, and a sparse
    /// checkout always has `info/sparse-checkout` in its own Git directory. Only when that file
    /// exists is `core.sparseCheckout` asked, because disabling sparse checkout leaves the file.
    pub fn repository_shape(&self, directory: &Path, git_directory: Option<&Path>) -> RepositoryShape {
        let bare = self.try_trimmed(&["rev-parse", "--is-bare-repository"], directory).as_deref() == Some("true");
        let Some(git_directory) = git_directory else {
            return RepositoryShape {
                bare,
                shallow: self.try_trimmed(&["rev-parse", "--is-shallow-repository"], directory).as_deref() == Some("true"),
                sparse: self.try_trimmed(&["config", "--bool", "core.sparseCheckout"], directory).as_deref() == Some("true"),
            };
        };
        // A linked worktree's `commondir` names the shared Git directory, relative to its own.
        let common = std::fs::read_to_string(git_directory.join("commondir"))
            .ok()
            .map(|text| git_directory.join(runner::strip_line_terminator(text)))
            .unwrap_or_else(|| git_directory.to_path_buf());
        let shallow = common.join("shallow").is_file();
        let sparse = git_directory.join("info").join("sparse-checkout").is_file()
            && self.try_trimmed(&["config", "--bool", "core.sparseCheckout"], directory).as_deref() == Some("true");
        RepositoryShape { bare, shallow, sparse }
    }

    /// Downloads the full history of a shallow repository from its remote.
    pub fn fetch_full_history(&self, directory: &Path) -> Result<()> {
        self.run(&["fetch", "--unshallow"], directory)?;
        Ok(())
    }

    /// Stops limiting the checkout to some folders, checking out every folder.
    pub fn show_all_folders(&self, directory: &Path) -> Result<()> {
        self.run(&["sparse-checkout", "disable"], directory)?;
        Ok(())
    }

    /// This checkout's own Git directory (per worktree), as an absolute path.
    pub fn git_directory(&self, directory: &Path) -> Result<PathBuf> {
        Ok(PathBuf::from(runner::strip_line_terminator(self.run(&["rev-parse", "--absolute-git-dir"], directory)?)))
    }

    pub fn current_operation(&self, directory: &Path) -> Result<Option<Operation>> {
        Ok(operation_in(&self.git_directory(directory)?))
    }

    pub(crate) fn current_branch(&self, directory: &Path) -> String {
        if let Some(branch) = self.try_trimmed(&["branch", "--show-current"], directory) {
            return branch;
        }
        match self.try_trimmed(&["rev-parse", "--short", "HEAD"], directory) {
            Some(head) => format!("Detached HEAD {head}"),
            None => "No commits yet".to_string(),
        }
    }

    pub(crate) fn head(&self, directory: &Path) -> Option<String> {
        self.try_trimmed(&["rev-parse", "--verify", "--quiet", "HEAD"], directory)
    }

    pub fn checkout_state(&self, directory: &Path) -> Result<CheckoutState> {
        let commands = vec![
            vec!["branch".to_string(), "--show-current".to_string()],
            vec!["rev-parse".into(), "--verify".into(), "--quiet".into(), "HEAD".into()],
            vec!["rev-parse".into(), "--absolute-git-dir".into()],
        ];
        let mut results = runner::run_concurrently(&commands, directory, &self.options()).into_iter();
        let branch = results.next().unwrap()?.trim().to_string();
        let head = results.next().unwrap().unwrap_or_default().trim().to_string();
        let git_directory = runner::strip_line_terminator(results.next().unwrap()?);
        let current_branch = if branch.is_empty() { self.current_branch(directory) } else { branch };
        Ok(CheckoutState {
            current_branch,
            head_hash: (!head.is_empty()).then_some(head),
            operation: operation_in(Path::new(&git_directory)),
        })
    }

    /// Confirms the checkout still has the branch and HEAD captured when an action was shown.
    pub fn require_checkout(
        &self,
        expected_branch: &str,
        expected_head: Option<&str>,
        command: &str,
        directory: &Path,
    ) -> Result<CheckoutState> {
        let state = self.checkout_state(directory)?;
        if state.current_branch != expected_branch || state.head_hash.as_deref() != expected_head {
            return Err(GitError::failed(command, CHECKOUT_CHANGED));
        }
        Ok(state)
    }

    pub(crate) fn require_finished_operation(&self, command: &str, directory: &Path) -> Result<()> {
        Self::check_finished_in(command, &self.git_directory(directory)?)
    }

    fn check_finished_in(command: &str, git_dir: &Path) -> Result<()> {
        if operation_in(git_dir).is_some() {
            return Err(GitError::failed(command, "Finish or abort the current Git operation before changing the working tree."));
        }
        Ok(())
    }

    pub(crate) fn resolve_commit(&self, revision: &str, directory: &Path) -> Result<String> {
        self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &format!("{revision}^{{commit}}")], directory)
    }

    // MARK: Snapshot

    /// The revisions the history log walks for `scope`, before the log's own options.
    ///
    /// Git's default, HEAD, fails on a repository without commits, so HEAD is named only once
    /// it resolves. An upstream is named by its object ID, never by its name. `hidden` names refs
    /// whose own commits the walk leaves out. `--exclude` before `--all` takes full ref names;
    /// before `--branches` it takes names without the `refs/heads/` prefix. `--all` still includes
    /// HEAD, so a hidden HEAD still shows.
    fn history_revisions(&self, scope: HistoryScope, root: &Path, hidden: &[String]) -> Vec<String> {
        match scope {
            HistoryScope::All => {
                let mut revisions: Vec<String> = hidden
                    .iter()
                    .filter(|reference| reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/"))
                    .map(|reference| format!("--exclude={}", glob_escape(reference)))
                    .collect();
                // Snapshot refs are kept out of the graph, so each snapshot is not a commit there.
                revisions.extend(["--exclude=refs/stash".to_string(), "--exclude=refs/nicegit/*".to_string(), "--all".to_string()]);
                revisions
            }
            HistoryScope::Local => {
                let mut revisions: Vec<String> = hidden
                    .iter()
                    .filter_map(|reference| reference.strip_prefix("refs/heads/").filter(|branch| !branch.is_empty()))
                    .map(|branch| format!("--exclude={}", glob_escape(branch)))
                    .collect();
                revisions.push("--branches".to_string());
                if self.head(root).is_some() {
                    revisions.push("HEAD".to_string());
                }
                revisions
            }
            HistoryScope::Current => {
                let mut revisions = Vec::new();
                if self.head(root).is_some() {
                    revisions.push("HEAD".to_string());
                }
                if let Some(upstream) = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "@{upstream}"], root) {
                    if is_object_id(&upstream) {
                        revisions.push(upstream);
                    }
                }
                if revisions.is_empty() {
                    // Without commits there is nothing to show. A pattern that names no ref
                    // (a space cannot appear in a ref name) keeps Git from falling back to HEAD.
                    revisions.push("--branches= ".to_string());
                }
                revisions
            }
        }
    }

    /// The revisions of a walk that shows one branch alone: the branch's commit, then HEAD, which
    /// is always shown. The branch is resolved to its object ID first. `None` when `reference` is
    /// not a local or remote-tracking branch, or no longer resolves to a commit.
    fn solo_revisions(&self, reference: &str, root: &Path) -> Option<Vec<String>> {
        if !(reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/")) {
            return None;
        }
        let tip = self.resolve_commit(reference, root).ok().filter(|tip| is_object_id(tip))?;
        let mut revisions = vec![tip];
        if self.head(root).is_some() {
            revisions.push("HEAD".to_string());
        }
        Some(revisions)
    }

    /// Reads the repository's state. Independent reads run at the same time, so a refresh takes
    /// about as long as its slowest command.
    pub fn load_snapshot(&self, selected: &Path, history_limit: usize) -> Result<Snapshot> {
        self.load_snapshot_scoped(selected, history_limit, HistoryScope::All)
    }

    /// Like `load_snapshot`, but the history covers only the branches `scope` names.
    pub fn load_snapshot_scoped(&self, selected: &Path, history_limit: usize, scope: HistoryScope) -> Result<Snapshot> {
        self.load_snapshot_filtered(selected, history_limit, scope, &[])
    }

    /// Like `load_snapshot_scoped`, but the history leaves out the commits that only the `hidden`
    /// refs reach. Each hidden entry is a full ref name, such as `refs/heads/feature`; entries
    /// that are not local or remote-tracking branches are ignored. `Current` ignores `hidden`.
    pub fn load_snapshot_filtered(
        &self,
        selected: &Path,
        history_limit: usize,
        scope: HistoryScope,
        hidden: &[String],
    ) -> Result<Snapshot> {
        self.load_snapshot_solo(selected, history_limit, scope, hidden, None)
    }

    /// Like `load_snapshot_filtered`, but when `solo` names a local or remote-tracking branch that
    /// still exists, the history is only that branch's commits and HEAD's. `scope` and `hidden` are
    /// then ignored. A `solo` that does not resolve to a commit is ignored, and the history is
    /// loaded as `scope` and `hidden` say.
    pub fn load_snapshot_solo(
        &self,
        selected: &Path,
        history_limit: usize,
        scope: HistoryScope,
        hidden: &[String],
        solo: Option<&str>,
    ) -> Result<Snapshot> {
        self.load_snapshot_with_filter(selected, history_limit, scope, hidden, solo, &HistoryFilter::default())
    }

    /// Like `load_snapshot_solo`, with the history narrowed by `filter`: only the commits by the
    /// filter's author, and the commits that touch its path, as `git log -- <path>` shows them. The
    /// author is matched literally and without regard to case. HEAD is shown only when it matches.
    pub fn load_snapshot_with_filter(
        &self,
        selected: &Path,
        history_limit: usize,
        scope: HistoryScope,
        hidden: &[String],
        solo: Option<&str>,
        filter: &HistoryFilter,
    ) -> Result<Snapshot> {
        self.load_snapshot_from(None, selected, history_limit, scope, hidden, solo, filter)
    }

    /// Loads a snapshot as `load_snapshot_with_filter` does. `known_root` is the root a previous
    /// snapshot of this checkout reported: when its `.git` is still there, it is used as the root
    /// rather than asking Git again, which saves a Git process before the reads can start.
    #[allow(clippy::too_many_arguments)]
    pub fn load_snapshot_from(
        &self,
        known_root: Option<&Path>,
        selected: &Path,
        history_limit: usize,
        scope: HistoryScope,
        hidden: &[String],
        solo: Option<&str>,
        filter: &HistoryFilter,
    ) -> Result<Snapshot> {
        let root = match known_root.filter(|root| root.join(".git").exists()) {
            Some(root) => root.to_path_buf(),
            None => self.repository_root(selected)?,
        };
        let limit = history_limit.max(1);
        let log_format = format!("--pretty=format:{LOG_FORMAT}");
        let branch_format = format!("--format={BRANCH_FORMAT}");
        let stash_format = format!("--format={STASH_FORMAT}");
        let count = (limit + 1).to_string();
        let revisions = match solo.and_then(|reference| self.solo_revisions(reference, &root)) {
            Some(revisions) => revisions,
            None => self.history_revisions(scope, &root, hidden),
        };
        // Literal pathspecs come from the runner, which sets them for `log`, so the path is
        // matched as written.
        let author_options = author_arguments(filter);
        let path = filter.path_text();
        let mut log = vec!["log"];
        log.extend(revisions.iter().map(String::as_str));
        log.extend(["--topo-order", "--decorate=short", "--date=relative", "-n", count.as_str()]);
        log.extend(author_options.iter().map(String::as_str));
        log.extend([log_format.as_str(), "--"]);
        log.extend(path);
        let commands: Vec<Vec<String>> = [
            vec!["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            vec!["branch", "--all", &branch_format],
            log,
            vec!["remote", "-v"],
            vec!["worktree", "list", "--porcelain", "-z"],
            vec!["for-each-ref", "--sort=-version:refname", "--format=%(refname:strip=2)%09%(objectname)", "refs/tags"],
            vec!["rev-parse", "--absolute-git-dir"],
            vec!["rev-list", "--left-right", "--count", "HEAD...@{upstream}", "--"],
            vec!["stash", "list", &stash_format],
        ]
        .into_iter()
        .map(|command| command.into_iter().map(str::to_string).collect())
        .collect();
        let mut results = runner::run_concurrently(&commands, &root, &self.options());
        let counts = std::mem::replace(&mut results[7], Ok(String::new())).unwrap_or_default();
        let outputs: Vec<String> = results.into_iter().collect::<Result<_>>()?;

        let status = parse_status(&outputs[0]);
        let branches = parse_branches(&outputs[1]);
        let current = branches.iter().find(|branch| branch.is_current).cloned();
        let current_branch = match &current {
            Some(branch) if !branch.is_detached() => branch.name.clone(),
            _ => self.current_branch(&root),
        };
        let head_hash = current.as_ref().map(|branch| branch.tip.clone()).or_else(|| self.head(&root));
        let commits = parse_log(&outputs[2]);
        let mut visible: Vec<Commit> = commits.iter().take(limit).cloned().collect();
        // Keep HEAD visible even when other branches fill the first page. With a filter, HEAD is
        // fetched only if it matches: `--topo-order` puts HEAD first, so `-1` reports HEAD itself.
        if let Some(head) = &head_hash {
            if !visible.iter().any(|commit| &commit.hash == head) {
                if let Some(commit) = commits.iter().find(|commit| &commit.hash == head) {
                    visible.push(commit.clone());
                } else {
                    let mut head_log = vec!["log", "-1", "--topo-order", "--decorate=short"];
                    head_log.extend(author_options.iter().map(String::as_str));
                    head_log.extend([log_format.as_str(), "HEAD", "--"]);
                    head_log.extend(path);
                    if let Ok(output) = self.run(&head_log, &root) {
                        visible.extend(parse_log(&output).into_iter().take(1).filter(|commit| filter.is_empty() || &commit.hash == head));
                    }
                }
            }
        }
        let mut worktrees = parse_worktrees(&outputs[4]);
        crate::agents::attach_agent_records(&mut worktrees);
        let mut snapshot = Snapshot {
            root_path: root.to_string_lossy().into_owned(),
            name: root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            current_branch,
            status,
            branches,
            has_more_commits: commits.len() > limit,
            commits: visible,
            remotes: parse_remotes(&outputs[3]),
            remote_fetch_addresses: parse_remote_addresses(&outputs[3], "fetch"),
            remote_push_addresses: parse_remote_addresses(&outputs[3], "push"),
            worktrees,
            stashes: parse_stashes(&outputs[8]),
            head_hash,
            ..Snapshot::default()
        };
        for (name, tip) in parse_tags(&outputs[5]) {
            snapshot.tags.push(name.clone());
            snapshot.tag_tips.insert(name, tip);
        }
        if let Some(upstream) = current.as_ref().and_then(|branch| branch.upstream.clone()) {
            let values: Vec<usize> = counts.split_whitespace().filter_map(|value| value.parse().ok()).collect();
            let short =
                upstream.strip_prefix("refs/remotes/").or_else(|| upstream.strip_prefix("refs/heads/")).unwrap_or(&upstream).to_string();
            snapshot.upstream = Some(short);
            if let [ahead, behind] = values[..] {
                snapshot.ahead = Some(ahead);
                snapshot.behind = Some(behind);
            }
        }
        let git_directory = PathBuf::from(runner::strip_line_terminator(outputs[6].clone()));
        snapshot.operation = operation_in(&git_directory);
        snapshot.rebase_stopped_for_edit = edit_stop_in(&git_directory, &snapshot.status);
        snapshot.bisecting = git_directory.join("BISECT_START").exists();
        snapshot.has_gitmodules = root.join(".gitmodules").exists();
        snapshot.absolute_git_dir = Some(git_directory);
        snapshot.reused_resolutions = self.reused_resolutions_for(&snapshot.status, &root);
        Ok(snapshot)
    }

    /// Refreshes only the working-tree status of `previous`, a snapshot of this checkout. Commits,
    /// branches, tags, stashes, remotes, and worktrees are taken from `previous` unchanged, so this
    /// is right only while none of them moved.
    ///
    /// It returns `Ok(None)`, meaning a full load is needed, when the branch, HEAD, upstream, or
    /// unfinished operation differs from `previous`, when the status output is incomplete, or when
    /// `previous` has no Git directory. An error is returned for a failed read, which the caller
    /// can treat as a full load too. The read never writes the index.
    pub fn quick_snapshot(&self, previous: &Snapshot, directory: &Path) -> Result<Option<Snapshot>> {
        let Some(git_directory) = previous.absolute_git_dir.as_deref() else { return Ok(None) };
        // Built here rather than reusing `self`, so a deliberate client cannot write the index.
        let quiet = GitClient::new();
        let output = quiet.run(&["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all"], directory)?;
        let status = parse_status_with_checkout(&output);
        if !status.is_complete {
            return Ok(None);
        }
        // Status names a detached HEAD "(detached)", and the snapshot names it "Detached HEAD <commit>".
        // That name follows HEAD, which is compared below.
        let same_branch = match status.branch.as_deref() {
            Some("(detached)") => previous.current_branch.starts_with("Detached HEAD "),
            Some(branch) => branch == previous.current_branch,
            None => false,
        };
        if !same_branch || status.head_hash != previous.head_hash || status.upstream != previous.upstream {
            return Ok(None);
        }
        // With an upstream, both counts must be present; without one, there are none.
        let (ahead, behind) = match (&status.upstream, status.ahead, status.behind) {
            (None, _, _) => (None, None),
            (Some(_), Some(ahead), Some(behind)) => (Some(ahead), Some(behind)),
            _ => return Ok(None),
        };
        if operation_in(git_directory) != previous.operation {
            return Ok(None);
        }
        let mut snapshot = previous.clone();
        snapshot.status = status.entries;
        snapshot.ahead = ahead;
        snapshot.behind = behind;
        snapshot.rebase_stopped_for_edit = edit_stop_in(git_directory, &snapshot.status);
        // A working-file change can add or remove .gitmodules; both checks are file checks.
        snapshot.bisecting = git_directory.join("BISECT_START").exists();
        snapshot.has_gitmodules = Path::new(&previous.root_path).join(".gitmodules").exists();
        // The conflicts may have changed, so the reused files are read again. The setting is kept
        // from `previous`, as the other repository settings are.
        snapshot.reused_resolutions = quiet.reused_resolutions_for(&snapshot.status, Path::new(&previous.root_path));
        Ok(Some(snapshot))
    }

    /// The conflicted files Git resolved from a recorded resolution, or none when the status has
    /// no conflict. A failed read reports none, rather than failing the whole snapshot.
    fn reused_resolutions_for(&self, status: &[StatusEntry], root: &Path) -> Vec<String> {
        if !status.iter().any(|entry| entry.kind == StatusKind::Conflicted) {
            return Vec::new();
        }
        self.rerere_reused_paths(root).unwrap_or_default()
    }

    pub fn load_status(&self, directory: &Path) -> Result<Vec<StatusEntry>> {
        Ok(parse_status(&self.run(&["status", "--porcelain=v1", "-z", "--untracked-files=all"], directory)?))
    }

    pub(crate) fn load_status_for(&self, directory: &Path, paths: &[&str]) -> Result<Vec<StatusEntry>> {
        let mut arguments = vec!["status", "--porcelain=v1", "-z", "--untracked-files=all", "--"];
        arguments.extend_from_slice(paths);
        Ok(parse_status(&self.run(&arguments, directory)?))
    }

    // MARK: Changes

    pub fn stage(&self, path: &str, directory: &Path) -> Result<()> {
        self.run(&["add", "--", path], directory).map(drop)
    }

    /// Stages several paths in one Git process, each as `stage` stages one. A deleted path stages
    /// its removal. The runner sets literal pathspecs for `add`, so a name with glob characters
    /// selects only itself.
    pub fn stage_paths(&self, paths: &[String], directory: &Path) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut arguments = vec!["add", "--"];
        arguments.extend(paths.iter().map(String::as_str));
        if paths.len() >= MANY_FILES {
            self.run_adding_many(&arguments, directory)
        } else {
            self.run(&arguments, directory).map(drop)
        }
    }

    pub fn stage_all(&self, directory: &Path) -> Result<()> {
        self.run_adding_many(&["add", "--all"], directory)
    }

    /// Runs `git add` for what may be many files, writing their contents into one pack rather than
    /// a file each. Git streams a file into a pack when it is larger than `core.bigFileThreshold`,
    /// so a threshold of one byte sends every new file there. Creating thousands of small files is
    /// what makes a large add slow: one pack made 5,000 new files stage about eight times faster.
    /// A file that needs a filter or line-ending conversion is still added the usual way, and the
    /// setting applies to this command only, so diffs and later commands are unaffected. Git's
    /// housekeeping later combines the packs.
    fn run_adding_many(&self, arguments: &[&str], directory: &Path) -> Result<()> {
        const ONE_PACK: &[(&str, &str)] =
            &[("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", "core.bigFileThreshold"), ("GIT_CONFIG_VALUE_0", "1")];
        runner::run(arguments, directory, &RunOptions { env: ONE_PACK, ..self.options() }).map(drop)
    }

    pub fn unstage(&self, entry: Selected, directory: &Path) -> Result<()> {
        let mut arguments = vec!["restore", "--staged", "--", entry.path.as_str()];
        // A detected copy carries a source path too, but only the copied path is unstaged.
        if entry.kind == StatusKind::Renamed {
            if let Some(original) = entry.original_path.as_deref() {
                arguments.push(original);
            }
        }
        self.restore_staged(&arguments, &["rm", "--cached", "--force", "--", &entry.path], directory)
    }

    pub fn unstage_all(&self, directory: &Path) -> Result<()> {
        self.restore_staged(&["restore", "--staged", "--", "."], &["rm", "--cached", "--force", "-r", "--quiet", "--", "."], directory)
    }

    fn restore_staged(&self, restore: &[&str], unborn: &[&str], directory: &Path) -> Result<()> {
        // Try the normal operation first so repositories with commits need
        // just one Git process. Only a missing HEAD permits the fallback.
        let Err(error) = self.run(restore, directory) else { return Ok(()) };
        let options = RunOptions { accepted: &[0, 1], ..self.options() };
        match runner::run(&["rev-parse", "--verify", "--quiet", "HEAD"], directory, &options) {
            Ok(head) if head.is_empty() => self.run(unborn, directory).map(drop),
            _ => Err(error),
        }
    }

    /// Discards staged and unstaged changes to one path, or removes it when untracked. Refuses
    /// if the path changed since it was selected, and verifies it is clean afterwards.
    pub fn discard(&self, entry: Selected, directory: &Path) -> Result<()> {
        let rename_source = (entry.kind == StatusKind::Renamed).then_some(entry.original_path.as_deref()).flatten();
        let mut paths = vec![entry.path.as_str()];
        paths.extend(rename_source);
        if !self.load_status_for(directory, &paths)?.contains(entry) {
            return Err(GitError::failed("discard", CHANGED_SINCE_SELECTED));
        }
        if entry.kind == StatusKind::Untracked {
            self.run(&["clean", "--force", "--", &entry.path], directory)?;
        } else if self.head(directory).is_none() {
            self.run(&["rm", "--force", "--", &entry.path], directory)?;
        } else {
            let mut arguments = vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"];
            arguments.extend_from_slice(&paths);
            self.run(&arguments, directory)?;
        }
        // Git can report success while changes remain, for example in a dirty submodule.
        let after = self.load_status(directory)?;
        if after.iter().any(|remaining| paths.contains(&remaining.path.as_str())) {
            let message = if entry.kind == StatusKind::Untracked {
                "Git could not remove this untracked path. Nested repositories require manual removal."
            } else {
                "Changes remain after Git restored this path. If it is a submodule, open it and discard its changes there."
            };
            return Err(GitError::failed("discard", message));
        }
        Ok(())
    }

    /// The diff of one file with Git's default context.
    pub fn diff(&self, entry: Selected, staged: bool, directory: &Path) -> Result<String> {
        self.diff_with(entry, staged, DiffRequest::default(), directory)
    }

    /// The diff of one file, hiding whitespace-only changes and showing the requested context
    /// when asked. Untracked files are shown whole, as new files, and ignore the whitespace option.
    pub fn diff_with(&self, entry: Selected, staged: bool, request: DiffRequest, directory: &Path) -> Result<String> {
        let context = request.context.argument();
        if entry.kind == StatusKind::Untracked {
            let mut arguments = vec!["diff", "--no-index", "--no-ext-diff", "--no-color"];
            arguments.extend(context.as_deref());
            arguments.extend(["--", "/dev/null", entry.path.as_str()]);
            return self.run_accepting(&arguments, directory, &[0, 1]);
        }
        let mut arguments = vec!["diff", "--no-ext-diff", "--no-color"];
        if request.ignore_whitespace {
            arguments.push("-w");
        }
        arguments.extend(context.as_deref());
        if staged {
            arguments.push("--cached");
        }
        arguments.extend(["--", entry.path.as_str()]);
        // Only a rename shows its source; a copy's source is unchanged.
        if entry.kind == StatusKind::Renamed && staged {
            arguments.extend(entry.original_path.as_deref());
        }
        self.run(&arguments, directory)
    }

    // MARK: Commits

    pub fn commit(&self, message: &str, directory: &Path) -> Result<()> {
        self.commit_with_options(message, false, None, directory)
    }

    /// Commits the staged changes. With `skip_hooks`, `--no-verify` leaves out the pre-commit and
    /// commit-msg hooks. `sign` picks signing for this commit: `None` follows the configuration,
    /// `Some(true)` signs with `-S`, and `Some(false)` passes `--no-gpg-sign`. A commit a hook
    /// refuses is `GitError::HookRejected`; one Git could not sign is `GitError::SigningRejected`.
    pub fn commit_with_options(&self, message: &str, skip_hooks: bool, sign: Option<bool>, directory: &Path) -> Result<()> {
        let message = message.trim();
        if message.is_empty() {
            return Err(GitError::EmptyCommitMessage);
        }
        let mut arguments = vec!["commit", "--quiet"];
        if skip_hooks {
            arguments.push("--no-verify");
        }
        arguments.extend(sign_argument(sign));
        arguments.extend(["-m", message]);
        self.run_commit(&arguments, directory).map(drop).map_err(|error| self.refusal_by_hook(error, skip_hooks, directory))
    }

    /// Commits the staged changes as a `fixup!` commit for `target`, which is HEAD or an earlier
    /// commit on the current branch that is not a merge. Git writes the message from the target's
    /// subject, so the commit box's message is not used. An interactive rebase folds the commit
    /// into its target later, as Git's autosquash does. The branch and HEAD must still match what
    /// was shown, and `skip_hooks` and `sign` choose hooks and signing as `commit_with_options` does.
    pub fn commit_fixup(
        &self,
        target: &str,
        expected_branch: &str,
        expected_head: &str,
        skip_hooks: bool,
        sign: Option<bool>,
        directory: &Path,
    ) -> Result<()> {
        const COMMAND: &str = "fixup commit";
        let state = self.require_checkout(expected_branch, Some(expected_head), COMMAND, directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed(COMMAND, "Finish or abort the current Git operation first."));
        }
        let target = self.resolve_commit(target, directory)?;
        let parents = self.run_trimmed(&["show", "--no-patch", "--format=%P", &target, "--"], directory)?;
        if parents.split_whitespace().count() > 1 {
            return Err(GitError::failed(COMMAND, "Merge commits can't be fixed up here."));
        }
        if target != expected_head {
            self.run(&["merge-base", "--is-ancestor", &target, expected_head], directory)
                .map_err(|_| GitError::failed(COMMAND, "This commit is not part of the current branch's history."))?;
        }

        let entries = self.load_status(directory)?;
        if entries.iter().any(|entry| entry.kind == StatusKind::Conflicted) {
            return Err(GitError::failed(COMMAND, "Resolve the conflicted files first."));
        }
        if !entries.iter().any(StatusEntry::is_staged) {
            return Err(GitError::failed(COMMAND, "Stage the changes to commit as a fixup first."));
        }

        let fixup = format!("--fixup={target}");
        let mut arguments = vec!["commit", "--quiet", fixup.as_str()];
        if skip_hooks {
            arguments.push("--no-verify");
        }
        arguments.extend(sign_argument(sign));
        self.run_commit(&arguments, directory).map(drop).map_err(|error| self.refusal_by_hook(error, skip_hooks, directory))
    }

    /// Whether the repository has a signing setup, and whether `commit.gpgSign` signs commits by
    /// default. A set `user.signingKey`, `gpg.format`, or `commit.gpgSign` counts as configured;
    /// an empty value, such as the empty `gpg.format` some machines have, does not.
    pub fn signing_setup(&self, directory: &Path) -> Result<SigningSetup> {
        let is_set = |key: &str| -> Result<bool> { Ok(self.config(key, false, directory)?.is_some_and(|value| !value.is_empty())) };
        let sign_by_default = self.config("commit.gpgsign", true, directory)?.is_some_and(|value| value == "true");
        let configured = sign_by_default || is_set("user.signingkey")? || is_set("gpg.format")?;
        Ok(SigningSetup { configured, sign_by_default })
    }

    /// Reports a failed commit as a signing failure when Git could not sign it, and otherwise as a
    /// hook's refusal when hooks ran and a `pre-commit` or `commit-msg` hook is installed, unless
    /// Git's own checks explain the failure. Git prints the hook's output on failure, so the
    /// message is kept whole.
    fn refusal_by_hook(&self, error: GitError, skip_hooks: bool, directory: &Path) -> GitError {
        match error {
            GitError::CommandFailed { command, message } if is_signing_refusal(&message) => {
                GitError::SigningRejected { command, output: message }
            }
            GitError::CommandFailed { command, message }
                if !skip_hooks && !is_own_commit_refusal(&message) && self.commit_hooks_installed(directory) =>
            {
                GitError::HookRejected { command, output: message }
            }
            other => other,
        }
    }

    /// Whether a `pre-commit` or `commit-msg` hook is installed where Git looks for hooks, which
    /// honours `core.hooksPath`.
    fn commit_hooks_installed(&self, directory: &Path) -> bool {
        let Ok(output) = self.run(&["rev-parse", "--git-path", "hooks"], directory) else { return false };
        let hooks = directory.join(runner::strip_line_terminator(output));
        ["pre-commit", "commit-msg"].iter().any(|name| runner::is_executable(&hooks.join(name)))
    }

    /// The message in the file `commit.template` names, cleaned up as `git commit` cleans a
    /// message: comment lines go, trailing whitespace is trimmed, and blank lines at either end
    /// are dropped. `None` when the setting is unset, the file is missing, unreadable, not a
    /// regular file, or over 64 KB, or nothing is left after the cleanup.
    pub fn commit_template(&self, directory: &Path) -> Result<Option<String>> {
        // Read as a path, so a leading `~` expands as Git expands it.
        let Ok(value) = self.run_accepting(&["config", "--type=path", "--get", "commit.template"], directory, &[0, 1]) else {
            return Ok(None);
        };
        let value = runner::strip_line_terminator(value);
        if value.is_empty() {
            return Ok(None);
        }
        let mut path = PathBuf::from(&value);
        if path.is_relative() {
            // Git resolves a relative template against the top of the working tree.
            let Ok(root) = self.repository_root(directory) else { return Ok(None) };
            path = root.join(path);
        }
        let Ok(metadata) = std::fs::metadata(&path) else { return Ok(None) };
        if !metadata.is_file() || metadata.len() > COMMIT_TEMPLATE_LIMIT {
            return Ok(None);
        }
        let Ok(file) = std::fs::File::open(&path) else { return Ok(None) };
        // Reads one byte past the limit, so a file that grew since it was measured is still refused.
        let mut bytes = Vec::new();
        if file.take(COMMIT_TEMPLATE_LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > COMMIT_TEMPLATE_LIMIT {
            return Ok(None);
        }
        // Git's comment character is `core.commentChar`; `auto` picks one, which is taken as `#`.
        let comment = match self.config("core.commentchar", false, directory).ok().flatten() {
            Some(value) if value != "auto" => {
                let mut chars = value.chars();
                match (chars.next(), chars.next()) {
                    (Some(character), None) => character,
                    _ => '#',
                }
            }
            _ => '#',
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<&str> = Vec::new();
        for line in text.lines() {
            if line.starts_with(comment) {
                continue;
            }
            let line = line.trim_end();
            // Git's cleanup collapses a run of blank lines into one.
            if line.is_empty() && lines.last().is_some_and(|last| last.is_empty()) {
                continue;
            }
            lines.push(line);
        }
        let Some(first) = lines.iter().position(|line| !line.is_empty()) else { return Ok(None) };
        let last = lines.iter().rposition(|line| !line.is_empty()).unwrap_or(first);
        Ok(Some(lines[first..=last].join("\n")))
    }

    /// Replaces the last commit with one that also contains the staged changes.
    pub fn amend(&self, message: &str, expected_branch: &str, expected_head: &str, directory: &Path) -> Result<()> {
        self.amend_with_options(message, expected_branch, expected_head, false, None, directory)
    }

    /// Like `amend`, with `skip_hooks` leaving out the pre-commit and commit-msg hooks, and `sign`
    /// choosing signing as `commit_with_options` does.
    pub fn amend_with_options(
        &self,
        message: &str,
        expected_branch: &str,
        expected_head: &str,
        skip_hooks: bool,
        sign: Option<bool>,
        directory: &Path,
    ) -> Result<()> {
        let message = message.trim();
        if message.is_empty() {
            return Err(GitError::EmptyCommitMessage);
        }
        let state = self.require_checkout(expected_branch, Some(expected_head), "amend commit", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("amend commit", "Finish or abort the current Git operation before amending."));
        }
        let mut arguments = vec!["commit", "--quiet", "--amend"];
        if skip_hooks {
            arguments.push("--no-verify");
        }
        arguments.extend(sign_argument(sign));
        arguments.extend(["--message", message]);
        self.run_commit(&arguments, directory).map(drop).map_err(|error| self.refusal_by_hook(error, skip_hooks, directory))
    }

    /// The commit HEAD points to, if any.
    pub fn head_commit(&self, directory: &Path) -> Option<String> {
        self.head(directory)
    }

    pub fn commit_details(&self, hash: &str, directory: &Path) -> Result<CommitDetails> {
        let output = self.run(
            &[
                "show",
                "--no-patch",
                "--no-color",
                "--date=format:%e %b %Y, %H:%M",
                "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%ad%x1f%cn%x1f%cd%x1f%N%x00%B",
                hash,
                "--",
            ],
            directory,
        )?;
        // Notes come before the message, separated by NUL: neither notes nor a message can contain one.
        let fields: Vec<&str> = output.splitn(8, '\u{1f}').collect();
        let [hash, parents, author, email, author_date, committer, committer_date, notes_and_message] = fields[..] else {
            return Err(GitError::failed("show", "Git returned commit details in an unexpected format."));
        };
        let Some((notes, message)) = notes_and_message.split_once('\0') else {
            return Err(GitError::failed("show", "Git returned commit details in an unexpected format."));
        };
        Ok(CommitDetails {
            hash: hash.to_string(),
            parents: parents.split_whitespace().map(str::to_string).collect(),
            author: author.to_string(),
            author_email: email.to_string(),
            author_date: author_date.trim().to_string(),
            committer: committer.to_string(),
            committer_date: committer_date.trim().to_string(),
            notes: notes.trim().to_string(),
            message: message.trim_end().to_string(),
        })
    }

    pub fn commit_message(&self, hash: &str, directory: &Path) -> Result<String> {
        self.run(&["show", "--no-patch", "--format=%B", "--no-color", hash, "--"], directory)
    }

    /// Undoes the last commit on the current branch, keeping its changes staged.
    pub fn undo_last_commit(&self, expected_branch: &str, expected_head: &str, directory: &Path) -> Result<String> {
        let state = self.require_checkout(expected_branch, Some(expected_head), "undo commit", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("undo commit", "Finish or abort the current Git operation before undoing a commit."));
        }
        let parent = self
            .resolve_commit(&format!("{expected_head}^"), directory)
            .map_err(|_| GitError::failed("undo commit", "The first commit has no parent to return to."))?;
        self.run(&["reset", "--soft", &parent, "--"], directory)?;
        Ok(parent)
    }

    /// Moves the current branch to the commit it pointed to before an undo, while the index and
    /// working files still hold that commit's changes.
    pub fn redo_commit(&self, commit: &str, expected_branch: &str, expected_head: &str, directory: &Path) -> Result<()> {
        let state = self.require_checkout(expected_branch, Some(expected_head), "redo commit", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("redo commit", "Finish or abort the current Git operation first."));
        }
        let target = self.resolve_commit(commit, directory)?;
        self.run(&["reset", "--soft", &target, "--"], directory).map(drop)
    }

    pub fn reset(&self, target: &str, mode: ResetMode, expected_branch: &str, expected_head: &str, directory: &Path) -> Result<()> {
        let state = self.require_checkout(expected_branch, Some(expected_head), "reset", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("reset", "Finish or abort the current Git operation before resetting."));
        }
        let hash = self.resolve_commit(target, directory)?;
        self.run(&["reset", mode.flag(), &hash, "--"], directory).map(drop)
    }

    /// Patch and summary for a commit; merges show changes against their first parent.
    pub fn commit_diff(&self, hash: &str, path: Option<&str>, directory: &Path) -> Result<String> {
        let mut arguments = vec!["show", "--first-parent", "-m", "--format=", "--patch", "--no-ext-diff", "--no-color", hash, "--"];
        arguments.extend(path);
        self.run(&arguments, directory)
    }

    pub fn commit_diff_with(&self, hash: &str, path: Option<&str>, request: DiffRequest, directory: &Path) -> Result<String> {
        let context = request.context.argument();
        let mut arguments = vec!["show", "--first-parent", "-m", "--format=", "--patch", "--no-ext-diff", "--no-color"];
        if request.ignore_whitespace {
            arguments.push("-w");
        }
        arguments.extend(context.as_deref());
        arguments.extend([hash, "--"]);
        arguments.extend(path);
        self.run(&arguments, directory)
    }

    /// Files a commit changed, with Git's change letter, sorted by path.
    pub fn commit_files(&self, hash: &str, directory: &Path) -> Result<Vec<(String, String)>> {
        let output = self.run(
            &["diff-tree", "--root", "--no-commit-id", "--first-parent", "-m", "-r", "--no-renames", "--name-status", "-z", hash, "--"],
            directory,
        )?;
        let fields: Vec<&str> = output.split('\0').collect();
        let mut files: Vec<(String, String)> = fields
            .chunks(2)
            .filter(|pair| pair.len() == 2 && !pair[1].is_empty())
            .map(|pair| (pair[0].to_string(), pair[1].to_string()))
            .collect();
        files.sort_by(|a, b| a.1.cmp(&b.1));
        files.dedup();
        Ok(files)
    }

    // MARK: Branches

    pub(crate) fn require_branch_tip(&self, branch: &str, expected_tip: &str, directory: &Path) -> Result<()> {
        let current = self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &format!("refs/heads/{branch}")], directory)?;
        if current != expected_tip {
            return Err(GitError::failed("branch", BRANCH_CHANGED));
        }
        Ok(())
    }

    /// Switches to a local branch, carrying uncommitted changes across in a stash when needed.
    /// Returns true when changes were stashed and restored (or kept in a visible stash).
    pub fn checkout(&self, branch: &Branch, expected_branch: &str, expected_head: Option<&str>, directory: &Path) -> Result<bool> {
        self.require_checkout(expected_branch, expected_head, "switch branch", directory)?;
        self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        self.switch_preserving_changes(&["switch", "--no-overwrite-ignore", "--", &branch.name], &branch.name, directory)
    }

    /// Checks out a remote branch: switches to the one local branch tracking it, or creates one.
    pub fn checkout_remote(
        &self,
        branch: &Branch,
        remotes: &[String],
        expected_branch: &str,
        expected_head: Option<&str>,
        directory: &Path,
    ) -> Result<bool> {
        self.require_checkout(expected_branch, expected_head, "switch branch", directory)?;
        let reference = format!("refs/{}", branch.name);
        let current = self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &reference], directory)?;
        if current != branch.tip {
            return Err(GitError::failed(
                "checkout remote branch",
                "This remote branch changed since it was selected. Refresh and review it again.",
            ));
        }
        let branches = parse_branches(&self.run(&["branch", "--all", &format!("--format={BRANCH_FORMAT}")], directory)?);
        let tracking: Vec<&Branch> =
            branches.iter().filter(|b| !b.is_remote && b.upstream.as_deref() == Some(reference.as_str())).collect();
        if tracking.len() > 1 {
            return Err(GitError::failed(
                "checkout remote branch",
                "Several local branches track this remote branch. Choose the desired branch in Local.",
            ));
        }
        if let Some(existing) = tracking.first() {
            if existing.is_current {
                return Ok(false);
            }
            self.require_branch_tip(&existing.name, &existing.tip, directory)?;
            return self.switch_preserving_changes(&["switch", "--no-overwrite-ignore", "--", &existing.name], &existing.name, directory);
        }
        let remote = branch.remote_name(remotes).ok_or_else(|| {
            GitError::failed("checkout remote branch", "This remote is no longer available. Refresh and select a branch again.")
        })?;
        let remote_path = branch.name.strip_prefix("remotes/").unwrap_or(&branch.name);
        let preferred = &remote_path[remote.len() + 1..];
        let local_names: Vec<&str> = branches.iter().filter(|b| !b.is_remote).map(|b| b.name.as_str()).collect();
        let available = |name: &str| {
            !local_names
                .iter()
                .any(|local| *local == name || local.starts_with(&format!("{name}/")) || name.starts_with(&format!("{local}/")))
                && self.run(&["check-ref-format", "--branch", name], directory).is_ok()
        };
        let mut name = preferred.to_string();
        if !available(&name) {
            // When remotes share a branch name, create a distinct local tracking branch.
            let flattened = remote_path.replace('/', "-");
            let base = if self.run(&["check-ref-format", "--branch", &flattened], directory).is_ok() {
                flattened.clone()
            } else {
                format!("remote-{flattened}")
            };
            name = base.clone();
            let mut suffix = 2;
            while !available(&name) {
                name = format!("{base}-{suffix}");
                suffix += 1;
            }
        }
        self.switch_preserving_changes(
            &["switch", "--no-overwrite-ignore", "--track", "--create", &name, "--", &reference],
            &reference,
            directory,
        )
    }

    pub(crate) fn switch_preserving_changes(&self, arguments: &[&str], target: &str, directory: &Path) -> Result<bool> {
        self.require_finished_operation("switch branch", directory)?;
        if self.load_status(directory)?.is_empty() {
            self.run(arguments, directory)?;
            return Ok(false);
        }
        let source = self.current_branch(directory);
        if source == target {
            return Ok(false);
        }
        let previous = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "refs/stash"], directory);
        let message = format!("NiceGit: changes from {source} before switching to {target}");
        self.run(&["stash", "push", "--include-untracked", "-m", &message], directory)?;
        let saved = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "refs/stash"], directory);
        let Some(stash) = saved.filter(|saved| Some(saved) != previous.as_ref()) else {
            return Err(GitError::failed(
                "switch branch",
                "Git could not save all working changes. The branch was not switched. Check the working tree and Stashes before retrying.",
            ));
        };
        let switched = (|| {
            // A superproject stash does not save dirty submodule files.
            if !self.load_status(directory)?.is_empty() {
                return Err(GitError::failed(
                    "switch branch",
                    "Git could not stash every change, including changes inside submodules. The branch was not switched.",
                ));
            }
            self.run(arguments, directory).map(drop)
        })();
        match switched {
            // The changes stay in the saved stash, listed in the sidebar, for the user to apply
            // on whichever branch they belong to.
            Ok(()) => Ok(true),
            Err(error) => {
                let restored =
                    self.run(&["stash", "apply", "--index", &stash], directory).and_then(|_| self.drop_stash_by_hash(&stash, directory));
                if let Err(restore_error) = restored {
                    return Err(GitError::failed(
                        "switch branch",
                        format!(
                            "Switch failed: {error}\nYour changes are saved in stash {}. Automatic restoration also failed: {restore_error}",
                            &stash[..stash.len().min(12)]
                        ),
                    ));
                }
                Err(error)
            }
        }
    }

    /// Creates a branch at HEAD and checks it out.
    pub fn create_branch(&self, name: &str, expected_branch: &str, expected_head: Option<&str>, directory: &Path) -> Result<()> {
        self.create_and_checkout_branch(name, None, expected_branch, expected_head, "create branch", directory)
    }

    /// Creates a branch at `start`, a commit, or at HEAD when `start` is None, and checks it out.
    /// The checkout must still be `expected_branch` at `expected_head`, and no Git operation may be
    /// unfinished. A name that already exists is refused rather than replaced. The new branch
    /// tracks nothing, so the start point's remote branch is not made its upstream.
    pub(crate) fn create_and_checkout_branch(
        &self,
        name: &str,
        start: Option<&str>,
        expected_branch: &str,
        expected_head: Option<&str>,
        command: &str,
        directory: &Path,
    ) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(GitError::EmptyBranchName);
        }
        let state = self.require_checkout(expected_branch, expected_head, command, directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed(command, "Finish or abort the current Git operation before creating and checking out a branch."));
        }
        self.run(&["check-ref-format", "--branch", name], directory)?;
        let reference = format!("refs/heads/{name}");
        if self.try_trimmed(&["rev-parse", "--verify", "--quiet", &reference], directory).is_some() {
            return Err(GitError::failed(
                command,
                format!("A branch named {name} already exists. Check it out instead, or choose another name."),
            ));
        }
        // `--create` takes the new name as its own argument, so the name directly follows it.
        let arguments: Vec<&str> = match start {
            Some(commit) => vec!["switch", "--create", name, "--no-track", "--no-overwrite-ignore", commit],
            None => vec!["switch", "--create", name, "--no-overwrite-ignore"],
        };
        self.run(&arguments, directory).map(drop)
    }

    /// Creates a branch at a selected branch's displayed tip, without checking it out.
    pub fn create_branch_from(&self, name: &str, source: &Branch, directory: &Path) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(GitError::EmptyBranchName);
        }
        self.run(&["check-ref-format", "--branch", name], directory)?;
        let reference = if source.is_remote { format!("refs/{}", source.name) } else { format!("refs/heads/{}", source.name) };
        let current = self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &reference], directory)?;
        if current != source.tip {
            return Err(GitError::failed("branch", BRANCH_CHANGED));
        }
        self.run(&["branch", "--no-track", "--", name, &source.tip], directory).map(drop)
    }

    pub fn rename_branch(&self, branch: &Branch, name: &str, directory: &Path) -> Result<()> {
        let name = name.trim();
        self.run(&["check-ref-format", "--branch", name], directory)?;
        self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        self.run(&["branch", "--move", "--", &branch.name, name], directory).map(drop)
    }

    /// Deletes a local branch. Unmerged branches are deleted only with `force`, and then
    /// atomically against the tip that was shown, so a moved branch survives.
    pub fn delete_branch(&self, branch: &Branch, force: bool, directory: &Path) -> Result<()> {
        self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        if force {
            self.run(&["update-ref", "-d", &format!("refs/heads/{}", branch.name), &branch.tip], directory)?;
            let _ = self.run(&["config", "--remove-section", &format!("branch.{}", branch.name)], directory);
            Ok(())
        } else {
            self.run(&["branch", "--delete", "--", &branch.name], directory).map(drop)
        }
    }

    /// Starts a merge of the selected branch, after confirming both checkouts are as displayed.
    /// `style` chooses the merge commit, fast-forward, or squash behaviour; see [`MergeStyle`].
    pub fn merge(
        &self,
        source: &Branch,
        expected_branch: &str,
        expected_head: Option<&str>,
        style: MergeStyle,
        directory: &Path,
    ) -> Result<()> {
        let state = self.require_checkout(expected_branch, expected_head, "merge", directory)?;
        if state.operation.is_some() || !self.load_status(directory)?.is_empty() {
            return Err(GitError::failed("merge", "Commit or stash changes and finish the current operation first."));
        }
        let reference = if source.is_remote { format!("refs/{}", source.name) } else { format!("refs/heads/{}", source.name) };
        let current = self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &reference], directory)?;
        if current != source.tip {
            return Err(GitError::failed(
                "merge",
                "The selected branch changed since this action was selected. Refresh and review it again.",
            ));
        }
        if state.head_hash.is_some() {
            self.require_no_ignored_merge_collisions(&current, directory)?;
        }
        match style {
            MergeStyle::Default => self.run(&["merge", "--no-overwrite-ignore", "--no-edit", &current], directory).map(drop),
            MergeStyle::NoFastForward => {
                self.run(&["merge", "--no-ff", "--no-overwrite-ignore", "--no-edit", &current], directory).map(drop)
            }
            MergeStyle::Squash => {
                if state.head_hash.is_none() {
                    return Err(GitError::failed("merge", "Squash needs a commit to merge into."));
                }
                if self.run(&["merge-base", "--is-ancestor", &current, "HEAD"], directory).is_ok() {
                    return Err(GitError::failed("merge", "Already up to date: there is nothing to squash."));
                }
                // A squash that conflicts leaves no MERGE_HEAD, which Continue and Abort rely on, so
                // it is refused before anything changes.
                if matches!(self.preview_merge(&current, directory)?.outcome, MergeOutcome::Conflicts(_)) {
                    return Err(GitError::failed(
                        "merge",
                        "This squash would conflict. Merge normally instead, so you can resolve the conflicts and continue or abort.",
                    ));
                }
                self.run(&["merge", "--squash", "--no-overwrite-ignore", &current], directory)?;
                // The branch can differ from HEAD's history yet bring no change, as when its work
                // was already cherry-picked. Git then stages nothing but still writes SQUASH_MSG,
                // which a later commit in a terminal would pick up.
                if self.run(&["diff", "--cached", "--quiet"], directory).is_ok() {
                    let _ = std::fs::remove_file(self.git_directory(directory)?.join("SQUASH_MSG"));
                    return Err(GitError::failed("merge", "Already up to date: the branch brings no changes to squash."));
                }
                Ok(())
            }
        }
    }

    /// `--no-overwrite-ignore` does not protect divergent merges with the ort strategy, so check
    /// incoming paths against ignored local files first.
    pub(crate) fn require_no_ignored_merge_collisions(&self, target: &str, directory: &Path) -> Result<()> {
        let bases = self.run_accepting(&["merge-base", "--all", "HEAD", target], directory, &[0, 1])?;
        let mut candidates: Vec<String> = Vec::new();
        for base in bases.split_whitespace() {
            let paths = self.run(&["diff", "--name-only", "--no-renames", "--diff-filter=ACMRT", "-z", base, target, "--"], directory)?;
            for path in paths.split('\0').filter(|path| !path.is_empty()) {
                let components: Vec<&str> = path.split('/').collect();
                let mut prefix = PathBuf::new();
                let mut relative = String::new();
                for (index, component) in components.iter().enumerate() {
                    prefix.push(component);
                    if !relative.is_empty() {
                        relative.push('/');
                    }
                    relative.push_str(component);
                    let Ok(metadata) = std::fs::symlink_metadata(directory.join(&prefix)) else { break };
                    if !metadata.is_dir() || index == components.len() - 1 {
                        candidates.push(relative.clone());
                        break;
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        candidates.sort();
        candidates.dedup();
        let mut arguments = vec!["ls-files", "--others", "--ignored", "--exclude-standard", "-z", "--"];
        arguments.extend(candidates.iter().map(String::as_str));
        if !self.run(&arguments, directory)?.is_empty() {
            return Err(GitError::failed(
                "merge",
                "Ignored local files would be overwritten by the incoming changes. Move or back them up first.",
            ));
        }
        Ok(())
    }

    pub fn continue_operation(&self, operation: Operation, directory: &Path) -> Result<()> {
        // Git refuses to continue a rebase while any tracked file has unstaged changes, but it
        // reports that on stdout with a misleading message about conflicts, which the app does
        // not read. Check first, so the refusal says what to do.
        if operation == Operation::Rebase
            && self
                .load_status(directory)?
                .iter()
                .any(|entry| !matches!(entry.kind, StatusKind::Untracked | StatusKind::Conflicted) && entry.is_unstaged())
        {
            return Err(GitError::failed("rebase", "cannot rebase: You have unstaged changes. Stage or discard them, then continue."));
        }
        self.run(&[operation.name(), "--continue"], directory).map(drop)
    }

    pub fn abort_operation(&self, operation: Operation, directory: &Path) -> Result<()> {
        self.run(&[operation.name(), "--abort"], directory).map(drop)
    }

    // MARK: Remotes

    pub fn fetch(&self, directory: &Path) -> Result<()> {
        self.run(&["fetch", "--all", "--prune"], directory).map(drop)
    }

    /// Fetches one remote and prunes its deleted branches, leaving other remotes alone. The
    /// remote must still have the fetch addresses it was displayed with, so a changed address is
    /// never contacted.
    pub fn fetch_remote(&self, remote: &str, expected_fetch_addresses: &[String], directory: &Path) -> Result<()> {
        let expected = BTreeMap::from([(remote.to_string(), expected_fetch_addresses.to_vec())]);
        self.require_remote_addresses(&expected, remote, false, "fetch", directory)?;
        self.run(&["fetch", "--prune", "--", remote], directory).map(drop)
    }

    pub(crate) fn require_upstream(&self, expected: &str, command: &str, directory: &Path) -> Result<()> {
        let current = self.try_trimmed(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], directory);
        if current.as_deref() != Some(expected) {
            return Err(GitError::failed(
                command,
                "The upstream branch changed since this action was selected. Refresh and review it again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn require_remote_addresses(
        &self,
        expected: &BTreeMap<String, Vec<String>>,
        remote: &str,
        push: bool,
        command: &str,
        directory: &Path,
    ) -> Result<()> {
        let mut arguments = vec!["remote", "get-url"];
        if push {
            arguments.push("--push");
        }
        arguments.extend(["--all", "--", remote]);
        let current: Option<Vec<String>> = self.run(&arguments, directory).ok().map(|output| output.lines().map(str::to_string).collect());
        match (expected.get(remote), current) {
            (Some(displayed), Some(current)) if !displayed.is_empty() && *displayed == current => Ok(()),
            _ => Err(GitError::failed(command, "The remote address changed since this action was selected. Refresh and review it again.")),
        }
    }

    pub(crate) fn config(&self, key: &str, boolean: bool, directory: &Path) -> Result<Option<String>> {
        let mut arguments = vec!["config"];
        if boolean {
            arguments.push("--bool");
        }
        arguments.extend(["--get", key]);
        let value = self.run_accepting(&arguments, directory, &[0, 1])?;
        Ok((!value.is_empty()).then(|| value.trim().to_string()))
    }

    /// The strategy `git pull` would use for the current branch, from its configuration. Read
    /// before a pull is dispatched, when the setting asks to follow Git.
    pub fn configured_pull_strategy(&self, branch: &str, directory: &Path) -> Result<PullStrategy> {
        let branch_rebase = self.config(&format!("branch.{branch}.rebase"), false, directory)?;
        let pull_rebase = self.config("pull.rebase", false, directory)?;
        let pull_ff = self.config("pull.ff", false, directory)?;
        Ok(pull_strategy_from_config(branch_rebase.as_deref(), pull_rebase.as_deref(), pull_ff.as_deref()))
    }

    /// Whether the current branch's rebase setting rebases: a branch's own setting overrides
    /// `pull.rebase`.
    fn pull_config_rebases(&self, directory: &Path) -> Result<bool> {
        let branch = self.try_trimmed(&["symbolic-ref", "--quiet", "--short", "HEAD"], directory);
        let branch_key = branch.map(|branch| format!("branch.{branch}.rebase"));
        let key = match branch_key {
            Some(key) if self.config(&key, false, directory)?.is_some() => key,
            _ => "pull.rebase".to_string(),
        };
        let rebase = self.config(&key, false, directory)?;
        Ok(["merges", "m", "interactive", "i"].contains(&rebase.as_deref().unwrap_or(""))
            || self.config(&key, true, directory)?.as_deref() == Some("true"))
    }

    /// Whether a pull auto-stashes: `pull.autoStash` overrides the merge or rebase default, which
    /// is `rebase.autoStash` when `rebasing`, and `merge.autoStash` otherwise.
    pub(crate) fn pull_auto_stash(&self, rebasing: bool, directory: &Path) -> Result<bool> {
        if let Some(value) = self.config("pull.autostash", true, directory)? {
            return Ok(value == "true");
        }
        let setting = if rebasing { "rebase.autostash" } else { "merge.autostash" };
        Ok(self.config(setting, true, directory)?.as_deref() == Some("true"))
    }

    /// Fetches, then brings the upstream's commits into the current branch with `strategy`.
    /// `git pull` cannot protect ignored local files, so this fetches and integrates itself,
    /// rechecking the checkout after the network step. Conflicts stop the merge or rebase, which
    /// Continue and Abort then finish or cancel.
    pub fn pull(&self, snapshot: &Snapshot, strategy: PullStrategy, directory: &Path) -> Result<()> {
        let expected_head = snapshot.head_hash.as_deref();
        let state = self.require_checkout(&snapshot.current_branch, expected_head, "pull", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("pull", "Finish or abort the current Git operation before pulling."));
        }
        let expected_upstream =
            snapshot.upstream.as_deref().ok_or_else(|| GitError::failed("pull", "Set an upstream branch before pulling."))?;
        self.require_upstream(expected_upstream, "pull", directory)?;
        let remote = self.config(&format!("branch.{}.remote", snapshot.current_branch), false, directory)?.unwrap_or_default();
        if remote != "." {
            self.require_remote_addresses(&snapshot.remote_fetch_addresses, &remote, false, "pull", directory)?;
        }
        let recurse = self.config("submodule.recurse", true, directory)?.as_deref() == Some("true");
        // A fast-forward keeps the rebase setting that has always chosen the auto-stash default.
        let rebasing = match strategy {
            PullStrategy::FastForwardOnly => self.pull_config_rebases(directory)?,
            PullStrategy::Merge => false,
            PullStrategy::Rebase => true,
        };
        let auto_stash = self.pull_auto_stash(rebasing, directory)?;
        self.run(&["fetch"], directory)?;
        // Another client may switch checkouts during network activity.
        self.require_checkout(&snapshot.current_branch, expected_head, "pull", directory)?;
        let stash_flag = if auto_stash { "--autostash" } else { "--no-autostash" };
        match strategy {
            PullStrategy::FastForwardOnly => {
                self.run(&["merge", "--ff-only", "--no-overwrite-ignore", stash_flag, "FETCH_HEAD"], directory)?;
            }
            PullStrategy::Merge | PullStrategy::Rebase => {
                // The first FETCH_HEAD line is the upstream branch, the one a merge takes. It is
                // named by object ID, so the ignored-file check and the integration see one commit.
                let upstream = self.run_trimmed(&["rev-parse", "--verify", "FETCH_HEAD"], directory)?;
                self.require_no_ignored_merge_collisions(&upstream, directory)?;
                if strategy == PullStrategy::Merge {
                    self.run(&["merge", "--no-overwrite-ignore", "--no-edit", stash_flag, &upstream], directory)?;
                } else {
                    self.run(&["rebase", "--no-update-refs", stash_flag, &upstream], directory)?;
                }
            }
        }
        if recurse {
            self.run(&["submodule", "update", "--recursive", "--checkout"], directory)?;
        }
        Ok(())
    }

    /// Pushes only the current branch to its upstream, with an explicit refspec and without
    /// mirroring or following tags, whatever the user's push settings.
    pub fn push(&self, snapshot: &Snapshot, directory: &Path) -> Result<()> {
        self.push_with_options(snapshot, false, directory)
    }

    /// Like `push`, with `skip_hooks` leaving out the pre-push hook.
    pub fn push_with_options(&self, snapshot: &Snapshot, skip_hooks: bool, directory: &Path) -> Result<()> {
        let (remote, upstream, head) = self.push_target(snapshot, "push", directory)?;
        let mirror = format!("remote.{remote}.mirror=false");
        let refspec = format!("{head}:{upstream}");
        let mut arguments = vec!["-c", &mirror, "push", "--no-follow-tags", "--recurse-submodules=no"];
        if skip_hooks {
            arguments.push("--no-verify");
        }
        arguments.extend(["--", &remote, &refspec]);
        self.run(&arguments, directory).map(drop)
    }

    /// The checks every push runs before it sends anything: the checkout is still the one
    /// `snapshot` describes, the branch has a remote branch as its upstream, and the upstream and
    /// the remote's push addresses are as displayed. Returns the remote, the upstream's full ref,
    /// and HEAD.
    fn push_target(&self, snapshot: &Snapshot, command: &str, directory: &Path) -> Result<(String, String, String)> {
        let branch = self
            .run_trimmed(&["symbolic-ref", "--quiet", "--short", "HEAD"], directory)
            .map_err(|_| GitError::failed(command, "Check out a branch before pushing."))?;
        let head = self.run_trimmed(&["rev-parse", "--verify", "HEAD"], directory)?;
        if branch != snapshot.current_branch || Some(head.as_str()) != snapshot.head_hash.as_deref() {
            return Err(GitError::failed(command, "The current branch changed since it was selected. Refresh and review the push again."));
        }
        let remote = self.config(&format!("branch.{branch}.remote"), false, directory)?.unwrap_or_default();
        let upstream = self.config(&format!("branch.{branch}.merge"), false, directory)?.unwrap_or_default();
        if remote.is_empty() || remote == "." || !upstream.starts_with("refs/heads/") {
            return Err(GitError::failed(command, "Set a remote branch as the upstream before pushing."));
        }
        if let Some(expected) = snapshot.upstream.as_deref() {
            self.require_upstream(expected, command, directory)?;
        }
        self.require_remote_addresses(&snapshot.remote_push_addresses, &remote, true, command, directory)?;
        Ok((remote, upstream, head))
    }

    /// Replaces the upstream branch with the current branch, as a forced push, but only while the
    /// remote branch still points to `expected_remote_tip` (the remote-tracking ref when the user
    /// confirmed). Every check of `push` applies; nothing else is pushed.
    pub fn force_push(&self, snapshot: &Snapshot, expected_remote_tip: &str, directory: &Path) -> Result<()> {
        const COMMAND: &str = "force push";
        if !is_object_id(expected_remote_tip) {
            return Err(GitError::failed(
                COMMAND,
                "The remote branch to replace is not identified by a valid object ID. Review the force push again.",
            ));
        }
        if snapshot.upstream.is_none() {
            return Err(GitError::failed(COMMAND, "Set an upstream branch before force pushing."));
        }
        let (remote, upstream, head) = self.push_target(snapshot, COMMAND, directory)?;
        let mirror = format!("remote.{remote}.mirror=false");
        let lease = format!("--force-with-lease={upstream}:{expected_remote_tip}");
        let refspec = format!("{head}:{upstream}");
        self.run(&["-c", &mirror, "push", "--no-follow-tags", "--recurse-submodules=no", &lease, "--", &remote, &refspec], directory)
            .map(drop)
    }

    /// What a force push would do: the remote-tracking branch's tip, which the lease expects on
    /// the remote, the commits on that tip the branch lacks, and the commits the branch would add.
    pub fn force_push_preview(&self, snapshot: &Snapshot, directory: &Path) -> Result<ForcePushPreview> {
        const COMMAND: &str = "force push";
        self.require_checkout(&snapshot.current_branch, snapshot.head_hash.as_deref(), COMMAND, directory)?;
        let upstream =
            snapshot.upstream.as_deref().ok_or_else(|| GitError::failed(COMMAND, "Set an upstream branch before force pushing."))?;
        let head = snapshot.head_hash.as_deref().ok_or_else(|| GitError::failed(COMMAND, "Make a commit before force pushing."))?;
        let reference = format!("refs/remotes/{upstream}");
        let remote_tip = self
            .try_trimmed(&["rev-parse", "--verify", "--quiet", "--end-of-options", &reference], directory)
            .filter(|tip| is_object_id(tip))
            .ok_or_else(|| GitError::failed(COMMAND, "This branch has no remote-tracking branch to compare with. Fetch first."))?;
        self.require_upstream(upstream, COMMAND, directory)?;
        let log_format = format!("--pretty=format:{LOG_FORMAT}");
        let removed =
            parse_log(&self.run(&["log", "--topo-order", "--max-count=50", &log_format, &remote_tip, "--not", head, "--"], directory)?);
        let removed_count = self.count_commits(&format!("{head}..{remote_tip}"), directory)?;
        let added_count = self.count_commits(&format!("{remote_tip}..{head}"), directory)?;
        Ok(ForcePushPreview { remote_tip, removed, removed_count, added_count })
    }

    /// The number of commits in `range`, a `A..B` revision range between resolved object IDs.
    fn count_commits(&self, range: &str, directory: &Path) -> Result<usize> {
        self.run_trimmed(&["rev-list", "--count", range, "--"], directory)?
            .parse()
            .map_err(|_| GitError::failed("force push", "Git returned a commit count in an unexpected format."))
    }

    /// Each local branch's distance from its upstream, for showing beside branch names. Read
    /// separately from the snapshot, as counting can take a while with many branches.
    pub fn branch_tracking(&self, directory: &Path) -> Result<std::collections::HashMap<String, crate::parsers::Tracking>> {
        let output = self.run(&["for-each-ref", "--format=%(refname)%09%(upstream:track,nobracket)", "refs/heads/"], directory)?;
        Ok(crate::parsers::parse_tracking(&output))
    }

    /// Commits the staged changes with `message`, then pushes that commit to the upstream, as
    /// Push would. Refuses before committing unless the branch and HEAD are still those in
    /// `snapshot` and the branch has an upstream; pushes only the commit just made, on top of
    /// that HEAD. If the push fails, the commit stays and the error says so.
    pub fn commit_and_push(&self, message: &str, snapshot: &Snapshot, directory: &Path) -> Result<()> {
        self.commit_and_push_with_options(message, snapshot, false, None, directory)
    }

    /// Like `commit_and_push`, with `skip_hooks` leaving out the commit's hooks and the pre-push hook,
    /// and `sign` choosing signing for the commit as `commit_with_options` does.
    pub fn commit_and_push_with_options(
        &self,
        message: &str,
        snapshot: &Snapshot,
        skip_hooks: bool,
        sign: Option<bool>,
        directory: &Path,
    ) -> Result<()> {
        const COMMAND: &str = "commit and push";
        let branch = self.run_trimmed(&["symbolic-ref", "--quiet", "--short", "HEAD"], directory).unwrap_or_default();
        let head = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "HEAD"], directory);
        if branch.is_empty() || branch != snapshot.current_branch || head != snapshot.head_hash {
            return Err(GitError::failed(COMMAND, "The current branch changed since it was shown. Refresh and try again."));
        }
        if snapshot.upstream.is_none() {
            return Err(GitError::failed(COMMAND, "Publish the branch before pushing commits to it."));
        }
        self.commit_with_options(message, skip_hooks, sign, directory)?;
        let committed = self.run_trimmed(&["rev-parse", "--verify", "HEAD"], directory)?;
        let parent = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "HEAD^"], directory);
        let still_here = self.run_trimmed(&["symbolic-ref", "--quiet", "--short", "HEAD"], directory).ok() == Some(branch);
        if parent != snapshot.head_hash || !still_here {
            return Err(GitError::failed(COMMAND, "The commit was made, but the branch moved meanwhile, so it was not pushed."));
        }
        let mut committed_snapshot = snapshot.clone();
        committed_snapshot.head_hash = Some(committed);
        self.push_with_options(&committed_snapshot, skip_hooks, directory)
            .map_err(|error| GitError::failed(COMMAND, format!("The commit was made, but pushing it failed: {error}")))
    }

    /// Pushes the current branch to `remote` under the same name and sets it as the upstream.
    pub fn publish(&self, remote: &str, snapshot: &Snapshot, directory: &Path) -> Result<()> {
        let branch = self
            .run_trimmed(&["symbolic-ref", "--quiet", "--short", "HEAD"], directory)
            .map_err(|_| GitError::failed("publish", "Check out a branch before publishing."))?;
        let head = self.run_trimmed(&["rev-parse", "--verify", "HEAD"], directory)?;
        if branch != snapshot.current_branch || Some(head.as_str()) != snapshot.head_hash.as_deref() {
            return Err(GitError::failed(
                "publish",
                "The current branch changed since it was selected. Refresh and review the publish again.",
            ));
        }
        self.require_remote_addresses(&snapshot.remote_push_addresses, remote, true, "publish", directory)?;
        let reference = format!("refs/heads/{branch}");
        let mirror = format!("remote.{remote}.mirror=false");
        let refspec = format!("{reference}:{reference}");
        self.run(
            &["-c", &mirror, "push", "--set-upstream", "--no-follow-tags", "--recurse-submodules=no", "--", remote, &refspec],
            directory,
        )
        .map(drop)
    }

    /// Pushes a local branch to the same-named branch on `remote`, with an explicit refspec,
    /// after confirming its tip and the remote's push addresses are as displayed.
    pub fn push_branch(
        &self,
        branch: &Branch,
        remote: &str,
        expected_push_addresses: &BTreeMap<String, Vec<String>>,
        directory: &Path,
    ) -> Result<()> {
        self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        self.require_remote_addresses(expected_push_addresses, remote, true, "push", directory)?;
        let reference = format!("refs/heads/{}", branch.name);
        let mirror = format!("remote.{remote}.mirror=false");
        let refspec = format!("{reference}:{reference}");
        self.run(&["-c", &mirror, "push", "--no-follow-tags", "--recurse-submodules=no", "--", remote, &refspec], directory).map(drop)
    }

    /// Rewrites only the HEAD commit's message; staged and unstaged edits are left out.
    pub fn amend_message(&self, message: &str, expected_branch: &str, expected_head: &str, directory: &Path) -> Result<()> {
        if message.trim().is_empty() {
            return Err(GitError::EmptyCommitMessage);
        }
        let state = self.require_checkout(expected_branch, Some(expected_head), "edit message", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("edit message", "Finish or abort the current Git operation first."));
        }
        self.run(&["commit", "--quiet", "--amend", "--only", "--message", message], directory).map(drop)
    }

    pub fn add_remote(&self, name: &str, address: &str, directory: &Path) -> Result<()> {
        self.run(&["remote", "add", "--", name.trim(), address.trim()], directory).map(drop)
    }

    // MARK: Stashes

    pub fn list_stashes(&self, directory: &Path) -> Result<Vec<Stash>> {
        Ok(parse_stashes(&self.run(&["stash", "list", &format!("--format={STASH_FORMAT}")], directory)?))
    }

    /// Saves the working changes that `options` take, and confirms that Git left only what they keep.
    pub fn save_stash(&self, message: &str, options: StashOptions, directory: &Path) -> Result<()> {
        if options.staged_only && (options.keep_index || options.include_untracked) {
            return Err(GitError::failed("stash", "Stashing only staged changes cannot keep the index or include untracked files."));
        }
        self.require_finished_operation("stash", directory)?;
        let before = self.load_status(directory)?;
        if options.staged_only {
            if let Some(problem) = staged_only_refusal(&before) {
                return Err(GitError::failed("stash", problem));
            }
        }
        let previous = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "refs/stash"], directory);
        let message =
            if message.trim().is_empty() { format!("WIP on {}", self.current_branch(directory)) } else { message.trim().to_string() };
        let mut arguments = vec!["stash", "push"];
        if options.staged_only {
            arguments.push("--staged");
        } else {
            if options.include_untracked {
                arguments.push("--include-untracked");
            }
            if options.keep_index {
                arguments.push("--keep-index");
            }
        }
        arguments.extend(["-m", &message]);
        let pushed = self.run(&arguments, directory);
        let saved = self.try_trimmed(&["rev-parse", "--verify", "--quiet", "refs/stash"], directory);
        let saved = saved.filter(|saved| Some(saved) != previous.as_ref());
        if let Err(error) = pushed {
            // Git can save a stash and then fail, as it does for some partly staged files.
            return Err(match saved {
                Some(saved) => GitError::failed(
                    "stash",
                    format!(
                        "Git saved stash {} and then stopped. Check your files and Stashes before continuing. {}",
                        &saved[..12.min(saved.len())],
                        command_reason(error)
                    ),
                ),
                None => error,
            });
        }
        let Some(saved) = saved else {
            return Err(GitError::failed("stash", "Git did not save any changes. Check any dirty submodules."));
        };
        let after = self.load_status(directory)?;
        let left_expected =
            if options.staged_only { staged_stash_left_expected(&before, &after) } else { stash_left_expected(&before, &after, options) };
        if !left_expected {
            return Err(GitError::failed(
                "stash",
                format!(
                    "Some changes were saved in stash {}, but changes remain in the working tree. Check submodules before proceeding.",
                    &saved[..12.min(saved.len())]
                ),
            ));
        }
        Ok(())
    }

    /// Renames a stash without changing its commit, so its object ID stays the same. Git stores
    /// the commit again under the new message, which puts it at the top of the list, and then the
    /// old entry is dropped. A stash already at the top cannot be stored again in place, because
    /// Git does nothing for a commit that is already the top entry. So it first gives way to a
    /// placeholder for its parent commit, which is dropped with the old entry.
    pub fn rename_stash(&self, stash: &Stash, new_message: &str, directory: &Path) -> Result<()> {
        const COMMAND: &str = "rename stash";
        let name = new_message.trim();
        if name.is_empty() {
            return Err(GitError::failed(COMMAND, "Enter a name for the stash."));
        }
        if name.chars().any(char::is_control) {
            return Err(GitError::failed(COMMAND, "A stash name must be a single line."));
        }
        let listed = self.require_listed_stash(stash, COMMAND, directory)?;
        if listed.message == name {
            return Ok(());
        }
        let entries = self.list_stashes(directory)?;
        if entries.iter().filter(|entry| entry.hash == listed.hash).count() != 1 {
            return Err(GitError::failed(COMMAND, "This stash is listed more than once. Refresh the repository, then rename it."));
        }
        let top = listed.reference == "stash@{0}";
        let placeholder = if top { Some(self.resolve_commit(&format!("{}^1", listed.hash), directory)?) } else { None };
        if let Some(parent) = &placeholder {
            if entries.iter().any(|entry| &entry.hash == parent) {
                return Err(GitError::failed(COMMAND, "The stash's parent commit is also a stash, so it cannot be renamed here."));
            }
            // `stash store` takes only stash-like commits, so the placeholder is set with `update-ref`.
            // It checks the stash is still the top entry, so a stash that moved is not replaced.
            self.run(&["update-ref", "-m", name, "refs/stash", parent, &listed.hash], directory)
                .map_err(|error| rename_failed(error, "moving it aside"))?;
        }
        self.run(&["stash", "store", "-m", name, &listed.hash], directory).map_err(|error| rename_failed(error, "storing it again"))?;
        if let Some(parent) = &placeholder {
            self.drop_entry_below_top(parent, directory)?;
        }
        self.drop_entry_below_top(&listed.hash, directory)?;

        let all = self.list_stashes(directory)?;
        let renamed: Vec<&Stash> = all.iter().filter(|entry| entry.hash == listed.hash).collect();
        let at_top = renamed.first().is_some_and(|entry| entry.reference == "stash@{0}" && entry.message == name);
        let placeholder_left = placeholder.as_ref().is_some_and(|parent| all.iter().any(|entry| &entry.hash == parent));
        if renamed.len() != 1 || !at_top || placeholder_left {
            return Err(GitError::failed(
                COMMAND,
                "The stash was renamed, but the stash list is not as expected. Check Stashes before continuing.",
            ));
        }
        Ok(())
    }

    /// Drops the one entry for `hash` that is not the top of the stash list. Git can list the same
    /// commit twice after a rename, and only the entry that was not renamed is removed.
    fn drop_entry_below_top(&self, hash: &str, directory: &Path) -> Result<()> {
        let below: Vec<Stash> =
            self.list_stashes(directory)?.into_iter().filter(|entry| entry.hash == hash && entry.reference != "stash@{0}").collect();
        let [entry] = below.as_slice() else {
            return Err(GitError::failed(
                "rename stash",
                "The stash was stored again, but its old entry could not be found. Check Stashes before continuing.",
            ));
        };
        // `stash drop` refuses the placeholder, which is not stash-like, so the entry is removed the
        // way `stash drop` removes one: from the reflog, without moving the top unless it is the top.
        let reflog_entry = format!("refs/{}", entry.reference);
        self.run(&["reflog", "delete", "--updateref", "--rewrite", &reflog_entry], directory).map(drop).map_err(|error| {
            GitError::failed(
                "rename stash",
                format!("The stash was renamed, but its old entry could not be removed. Delete the older entry. {}", command_reason(error)),
            )
        })
    }

    pub(crate) fn require_listed_stash(&self, stash: &Stash, command: &str, directory: &Path) -> Result<Stash> {
        self.list_stashes(directory)?
            .into_iter()
            .find(|listed| listed.hash == stash.hash)
            .ok_or_else(|| GitError::failed(command, "This stash no longer exists. Refresh the repository."))
    }

    pub fn apply_stash(&self, stash: &Stash, directory: &Path) -> Result<()> {
        // Resolve the Git directory while reading the stash list. Inspect the
        // operation markers only once both reads are complete, before applying.
        std::thread::scope(|scope| {
            let lookup = scope.spawn(|| self.git_directory(directory));
            let listed = self.require_listed_stash(stash, "stash apply", directory);
            let git_dir = lookup.join().expect("Git directory lookup")?;
            Self::check_finished_in("stash apply", &git_dir)?;
            listed.map(drop)
        })?;
        // The UI reads status after the action. Suppress Git's extra status
        // report while keeping --index and both stash membership checks.
        self.run(&["stash", "apply", "--quiet", "--index", &stash.hash], directory).map(drop)
    }

    pub fn pop_stash(&self, stash: &Stash, directory: &Path) -> Result<()> {
        self.apply_stash(stash, directory)?;
        self.drop_stash(stash, directory).map_err(|error| {
            GitError::failed("stash pop", format!("The stash was applied, but could not be removed. Do not apply it again. {error}"))
        })
    }

    /// Drops a stash by its object ID; positions can change outside the app.
    pub fn drop_stash(&self, stash: &Stash, directory: &Path) -> Result<()> {
        let current = self.require_listed_stash(stash, "stash drop", directory)?;
        self.run(&["stash", "drop", &current.reference], directory).map(drop)
    }

    pub(crate) fn drop_stash_by_hash(&self, hash: &str, directory: &Path) -> Result<()> {
        if let Some(saved) = self.list_stashes(directory)?.into_iter().find(|stash| stash.hash == hash) {
            self.run(&["stash", "drop", &saved.reference], directory).map_err(|error| {
                GitError::failed(
                    "switch branch",
                    format!(
                        "Changes were restored, but stash {} could not be removed. Do not apply it again. {error}",
                        &hash[..12.min(hash.len())]
                    ),
                )
            })?;
        }
        Ok(())
    }

    /// Makes a branch at the commit a stash was made on, switches to it, applies the stash there,
    /// and removes the stash once it applies. This takes the place of `git stash branch`, which
    /// checks out without `--no-overwrite-ignore` and names the stash by position.
    pub fn branch_from_stash(
        &self,
        name: &str,
        stash: &Stash,
        expected_branch: &str,
        expected_head: Option<&str>,
        directory: &Path,
    ) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(GitError::EmptyBranchName);
        }
        self.run(&["check-ref-format", "--branch", name], directory)?;
        let state = self.require_checkout(expected_branch, expected_head, "branch from stash", directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed(
                "branch from stash",
                "Finish or abort the current Git operation before creating a branch from a stash.",
            ));
        }
        self.require_listed_stash(stash, "branch from stash", directory)?;
        if !self.load_status(directory)?.is_empty() {
            return Err(GitError::failed(
                "branch from stash",
                "Commit, stash, or discard your changes before creating a branch from a stash.",
            ));
        }
        // A stash's first parent is the commit it was made on.
        let base = self.resolve_commit(&format!("{}^1", stash.hash), directory)?;
        self.run(&["switch", "--no-overwrite-ignore", "--no-track", "--create", name, &base], directory)?;
        self.run(&["stash", "apply", "--index", &stash.hash], directory).map_err(|error| {
            GitError::failed(
                "branch from stash",
                format!("Created and switched to {name}, but the stash could not be applied. It is kept. {error}"),
            )
        })?;
        self.drop_stash(stash, directory).map_err(|error| {
            GitError::failed(
                "branch from stash",
                format!("The stash was applied on {name}, but could not be removed. Do not apply it again. {error}"),
            )
        })
    }

    pub fn stash_diff(&self, stash: &Stash, directory: &Path) -> Result<String> {
        self.stash_diff_with(stash, DiffRequest::default(), directory)
    }

    /// A stash's changes, optionally leaving out whitespace-only changes and showing the requested context.
    pub fn stash_diff_with(&self, stash: &Stash, request: DiffRequest, directory: &Path) -> Result<String> {
        let context = request.context.argument();
        let mut args = vec!["stash", "show", "--include-untracked", "--patch", "--no-ext-diff", "--no-color"];
        if request.ignore_whitespace {
            args.push("--ignore-all-space");
        }
        args.extend(context.as_deref());
        args.push(&stash.hash);
        self.run(&args, directory)
    }

    /// The files a stash saved, sorted by path: its tracked changes against the commit it was
    /// made on, then its untracked files from the third parent. Renames are not detected, as
    /// in a commit's file list, so each path is listed once.
    pub fn stash_files(&self, stash: &Stash, directory: &Path) -> Result<Vec<StashFile>> {
        let commit = self.resolve_commit(&stash.hash, directory)?;
        let parent = self.resolve_commit(&format!("{commit}^1"), directory)?;
        let tracked = self.run(&["diff", "--name-status", "-z", "--no-renames", &parent, &commit, "--"], directory)?;
        let mut files: Vec<StashFile> =
            parse_name_status(&tracked).into_iter().map(|(status, path)| StashFile { status, path, untracked: false }).collect();
        if let Some(untracked) = self.stash_untracked_commit(&commit, directory) {
            let listing = self.run(&["ls-tree", "-r", "-z", "--full-tree", "--name-only", &untracked], directory)?;
            files.extend(listing.split('\0').filter(|path| !path.is_empty()).map(|path| StashFile {
                status: "A".to_string(),
                path: path.to_string(),
                untracked: true,
            }));
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// The commit holding a stash's untracked files, when the stash saved any.
    fn stash_untracked_commit(&self, commit: &str, directory: &Path) -> Option<String> {
        self.try_trimmed(&["rev-parse", "--verify", "--quiet", &format!("{commit}^3")], directory)
    }

    /// The patch for one file a stash saved. A tracked file is compared with the commit the
    /// stash was made on; an untracked file appears entirely as added lines.
    pub fn stash_file_diff(&self, stash: &Stash, file: &StashFile, request: DiffRequest, directory: &Path) -> Result<String> {
        let context = request.context.argument();
        let commit = self.resolve_commit(&stash.hash, directory)?;
        let (before, after) = if file.untracked {
            let untracked = self
                .stash_untracked_commit(&commit, directory)
                .ok_or_else(|| GitError::failed("stash diff", "This stash has no untracked files. Refresh the repository."))?;
            (self.empty_tree(directory)?, untracked)
        } else {
            (self.resolve_commit(&format!("{commit}^1"), directory)?, commit)
        };
        let mut arguments = vec!["diff", "--no-ext-diff", "--no-color"];
        if request.ignore_whitespace {
            arguments.push("--ignore-all-space");
        }
        arguments.extend(context.as_deref());
        // The runner passes literal pathspecs to `diff`, so a glob-like name matches only itself.
        arguments.extend([before.as_str(), after.as_str(), "--", file.path.as_str()]);
        self.run(&arguments, directory)
    }

    /// The object ID of the empty tree in this repository's format. Git writes it from empty input.
    fn empty_tree(&self, directory: &Path) -> Result<String> {
        self.run_trimmed(&["mktree"], directory)
    }

    // MARK: Patches

    /// One commit as an email-style patch, as `git format-patch` writes it.
    pub fn export_commit_patch(&self, hash: &str, directory: &Path) -> Result<String> {
        let resolved = self.resolve_commit(hash, directory)?;
        let parents = self.run(&["rev-list", "--parents", "-n", "1", &resolved], directory)?;
        if parents.split_whitespace().count() > 2 {
            return Err(GitError::failed(
                "format-patch",
                "Merge commits cannot be exported as a single patch. Select an individual commit.",
            ));
        }
        let files = self.run(&["diff-tree", "--root", "--no-commit-id", "--name-only", "-r", &resolved, "--"], directory)?;
        if files.is_empty() {
            return Err(GitError::failed("format-patch", "This commit has no file changes to export."));
        }
        let patch = self.run(
            &[
                "format-patch",
                "--stdout",
                "--root",
                "--no-cover-letter",
                "--no-signature",
                "--no-thread",
                "--no-attach",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "-1",
                &resolved,
                "--",
            ],
            directory,
        )?;
        if patch.is_empty() {
            return Err(GitError::failed("format-patch", "This commit has no exportable patch."));
        }
        Ok(patch)
    }

    /// The staged changes (`staged`) or the unstaged changes to tracked files as a patch that
    /// `git apply` accepts, with binary changes, for saving uncommitted work. `paths`, when given,
    /// limits it to those files; a renamed file's source path must be listed with its new path.
    /// Untracked files are included as new files only for unstaged changes and `include_untracked`.
    /// Folders, including nested repositories and links to folders, have no file contents to save
    /// and are skipped. Conflicted files are refused, since their diffs cannot be applied.
    pub fn working_changes_patch(
        &self,
        staged: bool,
        paths: Option<&[String]>,
        include_untracked: bool,
        directory: &Path,
    ) -> Result<String> {
        const NOTHING: &str = "There are no changes to save.";
        // An empty list would otherwise mean every file, so it is refused rather than run.
        if paths.is_some_and(<[String]>::is_empty) {
            return Err(GitError::failed("save patch", NOTHING));
        }
        let status = self.load_status(directory)?;
        let selected: Vec<&StatusEntry> = status.iter().filter(|entry| paths.is_none_or(|paths| paths.contains(&entry.path))).collect();
        if selected.iter().any(|entry| entry.kind == StatusKind::Conflicted) {
            return Err(GitError::failed("save patch", "Resolve conflicts before saving changes as a patch."));
        }
        // The prefixes are explicit, so `diff.noprefix` cannot produce a patch that `git apply` rejects.
        let mut arguments = vec![
            "diff",
            "--binary",
            "--full-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        if staged {
            arguments.push("--cached");
        }
        if let Some(paths) = paths {
            arguments.push("--");
            arguments.extend(paths.iter().map(String::as_str));
        }
        let mut patch = self.run(&arguments, directory)?;
        if include_untracked && !staged {
            for entry in selected.iter().filter(|entry| entry.kind == StatusKind::Untracked) {
                // `is_dir` follows links, so a link to a folder is skipped as well.
                if directory.join(&entry.path).is_dir() {
                    continue;
                }
                // Git exits with 1 when the files differ, which is the normal case here.
                patch.push_str(&self.run_accepting(
                    &[
                        "diff",
                        "--binary",
                        "--full-index",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--no-color",
                        "--src-prefix=a/",
                        "--dst-prefix=b/",
                        "--no-index",
                        "--",
                        "/dev/null",
                        &entry.path,
                    ],
                    directory,
                    &[0, 1],
                )?);
            }
        }
        if patch.is_empty() {
            return Err(GitError::failed("save patch", NOTHING));
        }
        Ok(patch)
    }

    /// Writes the files of `commit` to `destination` as a ZIP archive, inside a top folder named
    /// `prefix`, as `git archive` makes it. Nothing in the repository changes.
    ///
    /// Git's `export-ignore` and `export-subst` attributes apply, as they do for GitHub's
    /// "Download ZIP". Submodule contents are not included; Git archives only the commit's own
    /// files. An existing file at `destination` is replaced, so the caller must have confirmed
    /// that. The archive is written beside `destination` first and renamed over it only when
    /// complete, so a failed export never leaves a truncated ZIP in place of a good one.
    pub fn archive_commit(&self, commit: &str, prefix: &str, destination: &Path, directory: &Path) -> Result<()> {
        validate_archive_prefix(prefix)?;
        // Git receives the paths as text, so a destination that is not valid UTF-8 cannot be used.
        let destination = std::path::absolute(destination).map_err(|error| GitError::failed("archive", error.to_string()))?;
        if destination.to_str().is_none() {
            return Err(GitError::failed("archive", "Choose a save location whose name is valid UTF-8 text."));
        }
        let resolved = self.resolve_commit(commit, directory)?;
        let mut partial_name = destination.as_os_str().to_owned();
        partial_name.push(format!(".partial-{}", std::process::id()));
        let partial = PathBuf::from(partial_name);
        let output = format!("--output={}", partial.to_string_lossy());
        let prefix_argument = format!("--prefix={prefix}/");
        let written = self
            .run(&["archive", "--format=zip", &prefix_argument, &output, &resolved], directory)
            .and_then(|_| std::fs::rename(&partial, &destination).map_err(|error| GitError::failed("archive", error.to_string())));
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written
    }

    // MARK: Tags

    /// Creates a tag. A signed tag is always annotated, so it needs a message. Git signs it with
    /// the user's own signing setup, and it is not created when signing fails.
    pub fn create_tag(&self, name: &str, target: &str, message: Option<&str>, sign: bool, directory: &Path) -> Result<()> {
        let name = name.trim();
        let message = message.map(str::trim).filter(|message| !message.is_empty());
        if sign && message.is_none() {
            return Err(GitError::failed("create tag", "A signed tag needs a message."));
        }
        // git tag validates the tag name itself. Keep resolving the target
        // separately: it can be an arbitrary revision supplied by the user.
        let commit = self.resolve_commit(target, directory)?;
        if let (true, Some(message)) = (sign, message) {
            let signed = self.run(&["tag", "--sign", "--message", message, "--", name, &commit], directory);
            // Only a signing failure is reported as one; a name that is taken reads as Git says.
            return signed.map(drop).map_err(|error| match error {
                GitError::CommandFailed { message: reason, .. } if reason.contains("sign") || reason.contains("gpg") => {
                    GitError::failed("create tag", format!("The tag could not be signed: {reason}"))
                }
                other => other,
            });
        }
        match message {
            Some(message) => {
                self.run(&["-c", "tag.gpgSign=false", "tag", "--annotate", "--message", message, "--", name, &commit], directory)
            }
            None => self.run(&["-c", "tag.gpgSign=false", "tag", "--", name, &commit], directory),
        }
        .map(drop)
    }

    /// The object a local tag points to: the commit for a lightweight tag, or the tag object for
    /// an annotated one. The name must already have passed `create_tag`'s check.
    pub fn tag_tip(&self, name: &str, directory: &Path) -> Result<String> {
        self.run_trimmed(&["rev-parse", "--verify", "--end-of-options", &format!("refs/tags/{name}")], directory)
    }

    /// The tagger, date, message, and target of an annotated tag, or `None` for a lightweight tag,
    /// which has no tag object. The name must already have passed `create_tag`'s check.
    pub fn tag_details(&self, name: &str, directory: &Path) -> Result<Option<TagDetails>> {
        let reference = format!("refs/tags/{name}");
        self.run(&["check-ref-format", &reference], directory)?;
        // Git's pattern matches only this tag: no other tag can be named under it, as a tag
        // cannot be both a ref and a directory of refs.
        let output = self.run(&["for-each-ref", &format!("--format={TAG_DETAILS_FORMAT}"), &reference], directory)?;
        parse_tag_details(&output)
    }

    /// Deletes a tag only while it still points to the object shown when it was selected.
    pub fn delete_tag(&self, name: &str, expected_tip: &str, directory: &Path) -> Result<()> {
        self.run(&["update-ref", "-d", &format!("refs/tags/{name}"), expected_tip], directory)
            .map(drop)
            .map_err(|_| GitError::failed("delete tag", "This tag changed since it was selected. Refresh and review it again."))
    }

    /// The name and email commits use in this checkout, as Git resolves them, each empty when unset.
    /// One Git process reads both: `-z` gives each entry as its key, a newline, and its value, and
    /// a later entry overrides an earlier one, as Git's own precedence does.
    pub fn identity(&self, directory: &Path) -> (String, String) {
        let output = self.run_accepting(&["config", "-z", "--get-regexp", "^user\\.(name|email)$"], directory, &[0, 1]).unwrap_or_default();
        let (mut name, mut email) = (String::new(), String::new());
        for record in output.split_terminator('\0') {
            let Some((key, value)) = record.split_once('\n') else { continue };
            match key {
                "user.name" => name = value.trim().to_string(),
                "user.email" => email = value.trim().to_string(),
                _ => {}
            }
        }
        (name, email)
    }

    /// Paths of branches already checked out in other worktrees, which Git refuses to switch to.
    pub fn branches_in_other_worktrees(snapshot: &Snapshot) -> HashSet<String> {
        snapshot
            .worktrees
            .iter()
            .filter(|worktree| worktree.path != snapshot.root_path)
            .filter_map(|worktree| worktree.branch.clone())
            .collect()
    }
}

/// The unfinished operation recorded in a Git directory, if any.
pub fn operation_in(git_directory: &Path) -> Option<Operation> {
    let markers = [
        ("rebase-merge", Operation::Rebase),
        ("rebase-apply", Operation::Rebase),
        ("MERGE_HEAD", Operation::Merge),
        ("CHERRY_PICK_HEAD", Operation::CherryPick),
        ("REVERT_HEAD", Operation::Revert),
    ];
    for (marker, operation) in markers {
        if git_directory.join(marker).exists() {
            return Some(operation);
        }
    }
    // A manual conflict commit removes the per-commit marker but leaves the sequence's todo.
    let todo = std::fs::read_to_string(git_directory.join("sequencer").join("todo")).ok()?;
    todo.lines().find_map(|line| match line.split_whitespace().next() {
        Some("pick") => Some(Operation::CherryPick),
        Some("revert") => Some(Operation::Revert),
        _ => None,
    })
}

/// The flag for a commit's signing choice: `-S` to sign, `--no-gpg-sign` to leave it unsigned, and
/// nothing to follow the configuration.
fn sign_argument(sign: Option<bool>) -> Option<&'static str> {
    match sign {
        Some(true) => Some("-S"),
        Some(false) => Some("--no-gpg-sign"),
        None => None,
    }
}

/// Whether Git's failure text says it could not sign a commit: the signing program failed or could
/// not run, or the `gpg.format` setting is broken.
pub(crate) fn is_signing_refusal(message: &str) -> bool {
    // GnuPG reports through Git's own words; SSH signing reports ssh-keygen's, such as a key
    // file that cannot be loaded.
    [
        "gpg failed to sign",
        "error: cannot run gpg",
        "bad config variable 'gpg.format'",
        "Couldn't load public key",
        "ssh-keygen -Y sign is needed",
        "Failed to sign the data",
    ]
    .iter()
    .any(|sign| message.contains(sign))
}

/// Git's own reasons to refuse a commit, which no hook causes: nothing to commit, no identity,
/// unmerged files, a lock on the index, or a signing failure.
fn is_own_commit_refusal(message: &str) -> bool {
    [
        "nothing to commit",
        "nothing added to commit",
        "no changes added to commit",
        "Please tell me who you are",
        "Author identity unknown",
        "unable to auto-detect email address",
        "empty ident name",
        "Aborting commit due to empty commit message",
        "unmerged files",
        "index.lock",
        "failed to sign",
    ]
    .iter()
    .any(|sign| message.contains(sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_folders_must_be_relative_and_have_no_parent_parts() {
        for folder in ["a", "src/app", " docs ", "a\\b", "a..b"] {
            assert_eq!(sparse_folder_problem(folder), None, "{folder:?} is a folder inside the repository");
        }
        for folder in ["", "   ", "../x", "a/../b", "a\\..\\b", "..", "/abs", "\\abs", "C:foo", "C:\\x"] {
            assert!(sparse_folder_problem(folder).is_some(), "{folder:?} is refused");
        }
    }

    #[test]
    fn only_plain_local_paths_are_local() {
        for source in ["/srv/repo", "./repo", "../repo", "repo", "C:\\repo", "C:/repo", "C:repo"] {
            assert!(is_local_path(source), "{source:?} is a local path");
        }
        for source in ["https://example.com/a.git", "file:///srv/repo", "git@github.com:acme/app.git", "host:path", ""] {
            assert!(!is_local_path(source), "{source:?} is not a local path");
        }
    }

    #[test]
    fn a_local_folder_becomes_a_file_address_only_when_it_exists() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("my repo");
        std::fs::create_dir_all(&folder).expect("create folder");
        let address = clone_source(&folder.to_string_lossy(), dir.path());
        assert!(address.starts_with("file:///"), "{address}");
        assert!(address.ends_with("/my%20repo"), "spaces are percent-encoded: {address}");
        // A relative path is read from the folder Git clones into, as Git itself reads it.
        assert_eq!(clone_source("my repo", dir.path()), address);
        // Anything else is left for Git to judge.
        assert_eq!(clone_source("https://example.com/a.git", dir.path()), "https://example.com/a.git");
        assert_eq!(clone_source("missing", dir.path()), "missing");
    }

    #[test]
    fn default_clone_options_describe_a_full_clone() {
        assert_eq!(CloneOptions::default(), CloneOptions { depth: None, blobless: false, sparse_folders: Vec::new() });
    }

    #[test]
    fn pull_strategy_follows_git_config_in_git_precedence_order() {
        use PullStrategy::{FastForwardOnly, Merge, Rebase};
        // One row per case: branch.<name>.rebase, pull.rebase, pull.ff, and the strategy each gives.
        type Row<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>, PullStrategy);
        let table: [Row; 16] = [
            (None, None, None, FastForwardOnly),
            (None, None, Some("true"), Merge),
            (None, None, Some("false"), Merge),
            (None, None, Some("only"), FastForwardOnly),
            (None, Some("false"), None, Merge),
            (None, Some("true"), None, Rebase),
            (None, Some("merges"), None, Rebase),
            (None, Some("interactive"), None, Rebase),
            (None, Some("i"), None, Rebase),
            (None, Some("garbage"), None, FastForwardOnly),
            // The branch's own setting wins over pull.rebase, in both directions.
            (Some("false"), Some("true"), None, Merge),
            (Some("true"), Some("false"), None, Rebase),
            (Some("merges"), None, None, Rebase),
            // pull.ff=only wins over any rebase setting, as Git does.
            (Some("true"), None, Some("only"), FastForwardOnly),
            (None, Some("true"), Some("ONLY"), FastForwardOnly),
            (Some("false"), Some("false"), Some(" only "), FastForwardOnly),
        ];
        for (branch_rebase, pull_rebase, pull_ff, expected) in table {
            assert_eq!(
                pull_strategy_from_config(branch_rebase, pull_rebase, pull_ff),
                expected,
                "branch.rebase={branch_rebase:?} pull.rebase={pull_rebase:?} pull.ff={pull_ff:?}"
            );
        }
    }

    #[test]
    fn identity_reads_the_local_name_and_email() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let client = GitClient::new();
        client.run(&["init", "-q"], dir.path()).unwrap();
        client.run(&["config", "--local", "--", "user.name", "Ana Work"], dir.path()).unwrap();
        client.run(&["config", "--local", "--", "user.email", "ana@work.example"], dir.path()).unwrap();
        assert_eq!(client.identity(dir.path()), ("Ana Work".to_string(), "ana@work.example".to_string()));
    }

    #[test]
    fn signing_failures_are_told_apart_from_hook_refusals() {
        for message in [
            "error: gpg failed to sign the data\nfatal: failed to write commit object",
            "error: cannot run gpg: No such file or directory",
            "fatal: bad config variable 'gpg.format' in file '.git/config' at line 3",
            "error: Couldn't load public key /tmp/no-such-key: No such file or directory?\n\nfatal: failed to write commit object",
        ] {
            assert!(is_signing_refusal(message), "{message}");
        }
        assert!(!is_signing_refusal("error: the pre-commit hook refused the commit"));
        assert!(!is_signing_refusal("nothing to commit, working tree clean"));
        assert_eq!(sign_argument(Some(true)), Some("-S"));
        assert_eq!(sign_argument(Some(false)), Some("--no-gpg-sign"));
        assert_eq!(sign_argument(None), None);
    }

    #[test]
    fn glob_escape_prefixes_each_glob_character_with_a_backslash() {
        assert_eq!(glob_escape("refs/heads/feature"), "refs/heads/feature");
        assert_eq!(glob_escape(r"refs/heads/a*b?c[d\e"), r"refs/heads/a\*b\?c\[d\\e");
    }

    fn status(path: &str, index: char, work: char) -> StatusEntry {
        let kind = if index == '?' { StatusKind::Untracked } else { StatusKind::Modified };
        StatusEntry { path: path.into(), original_path: None, kind, index_status: index, work_tree_status: work }
    }

    const DEFAULT: StashOptions = StashOptions { keep_index: false, include_untracked: true, staged_only: false };
    const KEEP_INDEX: StashOptions = StashOptions { keep_index: true, include_untracked: true, staged_only: false };
    const TRACKED_ONLY: StashOptions = StashOptions { keep_index: false, include_untracked: false, staged_only: false };

    #[test]
    fn staged_only_leaves_unstaged_and_untracked_entries_unchanged() {
        let before = [status("a.txt", 'M', ' '), status("b.txt", ' ', 'M'), status("new.txt", '?', '?')];
        let after = [status("b.txt", ' ', 'M'), status("new.txt", '?', '?')];
        assert!(staged_stash_left_expected(&before, &after));
    }

    #[test]
    fn staged_only_with_a_staged_entry_left_is_unexpected() {
        let before = [status("a.txt", 'M', ' ')];
        assert!(!staged_stash_left_expected(&before, &[status("a.txt", 'M', ' ')]));
    }

    #[test]
    fn staged_only_with_an_unstaged_entry_that_changed_is_unexpected() {
        let before = [status("b.txt", ' ', 'M')];
        assert!(!staged_stash_left_expected(&before, &[]));
        assert!(!staged_stash_left_expected(&before, &[status("b.txt", ' ', 'D')]));
    }

    #[test]
    fn staged_only_refuses_a_file_with_both_staged_and_unstaged_changes() {
        let problem = staged_only_refusal(&[status("a.txt", 'M', 'M')]).expect("refused");
        assert!(problem.contains("a.txt") && problem.contains("staged and unstaged"), "{problem}");
        assert!(staged_only_refusal(&[status("a.txt", 'A', 'M')]).is_some(), "an added file with later edits is refused too");
    }

    #[test]
    fn staged_only_accepts_separate_staged_and_unstaged_files() {
        assert_eq!(staged_only_refusal(&[status("a.txt", 'M', ' '), status("b.txt", ' ', 'M'), status("new.txt", '?', '?')]), None);
    }

    #[test]
    fn staged_only_refuses_when_nothing_is_staged() {
        assert_eq!(staged_only_refusal(&[status("b.txt", ' ', 'M')]).as_deref(), Some("There are no staged changes to stash."));
        assert!(staged_only_refusal(&[]).is_some());
    }

    #[test]
    fn staged_only_refuses_conflicted_files() {
        let conflicted = StatusEntry {
            path: "merge.txt".into(),
            original_path: None,
            kind: StatusKind::Conflicted,
            index_status: 'U',
            work_tree_status: 'U',
        };
        assert!(staged_only_refusal(&[conflicted]).expect("refused").contains("conflicted"));
    }

    #[test]
    fn a_clean_tree_after_the_default_stash_is_expected() {
        let before = [status("a.txt", ' ', 'M'), status("new.txt", '?', '?')];
        assert!(stash_left_expected(&before, &[], DEFAULT));
    }

    #[test]
    fn untracked_files_left_without_include_untracked_are_expected_when_they_were_untracked_before() {
        let before = [status("a.txt", ' ', 'M'), status("new.txt", '?', '?')];
        let after = [status("new.txt", '?', '?')];
        assert!(stash_left_expected(&before, &after, TRACKED_ONLY));
        assert!(!stash_left_expected(&before, &after, DEFAULT), "with include_untracked, nothing untracked may remain");
    }

    #[test]
    fn an_untracked_file_that_was_not_there_before_is_unexpected() {
        let before = [status("a.txt", ' ', 'M')];
        let after = [status("appeared.txt", '?', '?')];
        assert!(!stash_left_expected(&before, &after, TRACKED_ONLY));
    }

    #[test]
    fn with_keep_index_a_staged_entry_with_a_clean_working_side_is_expected() {
        let before = [status("a.txt", 'M', ' '), status("b.txt", ' ', 'M')];
        let after = [status("a.txt", 'M', ' ')];
        assert!(stash_left_expected(&before, &after, KEEP_INDEX));
        assert!(!stash_left_expected(&before, &after, DEFAULT), "without keep_index, a staged entry must not remain");
    }

    #[test]
    fn with_keep_index_an_entry_that_still_has_unstaged_changes_is_unexpected() {
        let before = [status("a.txt", 'M', 'M')];
        let after = [status("a.txt", 'M', 'M')];
        assert!(!stash_left_expected(&before, &after, KEEP_INDEX));
    }

    #[test]
    fn with_keep_index_a_staged_side_that_changed_is_unexpected() {
        let before = [status("a.txt", 'M', ' ')];
        let after = [status("a.txt", 'A', ' ')];
        assert!(!stash_left_expected(&before, &after, KEEP_INDEX));
    }
}
