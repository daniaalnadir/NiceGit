use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Conflicted,
    Untracked,
}

impl StatusKind {
    pub fn title(self) -> &'static str {
        match self {
            StatusKind::Added => "Added",
            StatusKind::Modified => "Modified",
            StatusKind::Deleted => "Deleted",
            StatusKind::Renamed => "Renamed",
            StatusKind::Conflicted => "Conflict",
            StatusKind::Untracked => "Untracked",
        }
    }

    /// A one-letter badge for lists.
    pub fn letter(self) -> &'static str {
        match self {
            StatusKind::Added => "A",
            StatusKind::Modified => "M",
            StatusKind::Deleted => "D",
            StatusKind::Renamed => "R",
            StatusKind::Conflicted => "!",
            StatusKind::Untracked => "U",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StatusEntry {
    pub path: String,
    pub original_path: Option<String>,
    pub kind: StatusKind,
    pub index_status: char,
    pub work_tree_status: char,
}

impl StatusEntry {
    /// Unambiguous identity: Git paths can contain any separator used in display text.
    pub fn id(&self) -> String {
        format!("{}\0{}\0{}{}", self.original_path.as_deref().unwrap_or(""), self.path, self.index_status, self.work_tree_status)
    }

    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn is_staged(&self) -> bool {
        self.kind != StatusKind::Conflicted && self.index_status != ' ' && self.index_status != '?'
    }

    pub fn is_unstaged(&self) -> bool {
        self.kind == StatusKind::Conflicted || self.work_tree_status != ' '
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub tip: String,
    pub subject: String,
    pub upstream: Option<String>,
}

impl Branch {
    pub fn id(&self) -> String {
        format!("{}\0{}", if self.is_remote { "remote" } else { "local" }, self.name)
    }

    pub fn display_name(&self) -> String {
        // Git lists a detached HEAD as a parenthesised description rather than a branch name.
        if !self.is_remote && self.name.starts_with('(') && self.name.ends_with(')') {
            if let Some(start) = self.name.find("bisect started on ") {
                let rest = &self.name[start + "bisect started on ".len()..self.name.len() - 1];
                return format!("Bisecting from {rest}");
            }
            return format!("Detached HEAD at {}", short(&self.tip));
        }
        self.name.strip_prefix("remotes/").unwrap_or(&self.name).to_string()
    }

    /// The longest configured remote whose name prefixes this branch; remote names can contain slashes.
    pub fn remote_name<'a>(&self, remotes: &'a [String]) -> Option<&'a str> {
        if !self.is_remote {
            return None;
        }
        remotes
            .iter()
            .filter(|remote| self.name.starts_with(&format!("remotes/{remote}/")))
            .max_by_key(|remote| remote.len())
            .map(String::as_str)
    }

    pub fn is_detached(&self) -> bool {
        !self.is_remote && self.name.starts_with('(')
    }

    /// The branch's full ref name, such as `refs/heads/main` or `refs/remotes/origin/main`. Unlike
    /// the display name, it tells a local branch from a remote-tracking branch with the same text.
    pub fn full_ref(&self) -> String {
        if self.is_remote {
            format!("refs/{}", self.name)
        } else {
            format!("refs/heads/{}", self.name)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub refs: Vec<String>,
    pub subject: String,
    pub author_name: String,
    pub author_email: String,
    pub relative_date: String,
    pub commit_time: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub hash: String,
    pub reference: String,
    pub message: String,
    /// The commit the stash was made on, which is the stash commit's first parent. `None` when Git
    /// lists no parent for it. The commit graph draws the stash above this commit.
    pub base: Option<String>,
}

/// Which working changes a stash takes. The default is Git's own `stash push`: tracked changes
/// only, with the index cleared too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StashOptions {
    /// Leave staged changes in the index and the working files (`--keep-index`). The stash
    /// still holds a copy of them.
    pub keep_index: bool,
    /// Stash untracked files too (`--include-untracked`).
    pub include_untracked: bool,
    /// Stash only the staged changes (`--staged`). Unstaged and untracked changes stay where
    /// they are. Cannot be combined with `keep_index` or `include_untracked`.
    pub staged_only: bool,
}

/// A file a stash saved, with Git's change letter for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashFile {
    /// Git's change letter: `M`, `A`, `D`, or `T`. An untracked file is `A`.
    pub status: String,
    pub path: String,
    /// Saved as an untracked file, which the stash keeps under its third parent.
    pub untracked: bool,
}

/// An annotated tag's tagger, date, and message, from `GitClient::tag_details`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagDetails {
    /// The tagger's name, or their email when the tag records no name.
    pub tagger: String,
    /// When the tag was made, in Unix seconds, when Git recorded a date.
    pub date: Option<i64>,
    /// The message without any signature block, at most 2000 characters. A signed tag's message
    /// ends with "(signed)" in place of its signature.
    pub message: String,
    /// The object the tag names, as a full hash.
    pub target: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    pub branch: Option<String>,
    /// The checked-out commit, from the listing's `HEAD` line. None for a bare entry or before the first commit.
    pub head: Option<String>,
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    /// Why the worktree is locked, when a reason was given.
    pub lock_reason: Option<String>,
    pub is_prunable: bool,
    /// Why Git considers the worktree prunable, such as its folder being gone.
    pub prunable_reason: Option<String>,
    /// The task a coding agent was given when NiceGit created this worktree, read from its record.
    pub agent_task: Option<crate::agents::AgentTask>,
}

impl Worktree {
    /// The last component of the path, handling both `/` and `\` separators, or the whole path.
    pub fn folder_name(&self) -> String {
        let trimmed = self.path.trim_end_matches(['/', '\\']);
        trimmed.rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(&self.path).to_string()
    }

    /// The coding agent that made this worktree, guessed from its folder or its lock reason.
    pub fn agent(&self) -> Option<&'static str> {
        if let Some(task) = &self.agent_task {
            return Some(task.agent.name());
        }
        let path = self.path.replace('\\', "/");
        if path.contains("/.claude/worktrees/") || self.lock_reason.as_deref().is_some_and(|reason| reason.starts_with("claude agent")) {
            Some("Claude")
        } else if path.contains("/.codex/worktrees/") {
            Some("Codex")
        } else if path.contains("/.cursor/worktrees/") {
            Some("Cursor")
        } else {
            None
        }
    }
}

/// What a worktree's checkout looks like now, read by `GitClient::worktree_summaries`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeSummary {
    pub path: String,
    /// The HEAD commit's subject and commit time in Unix seconds, when HEAD has a commit.
    pub subject: Option<String>,
    pub committed_at: Option<i64>,
    /// Paths with any change (a staged-and-unstaged file counts once).
    pub changed_paths: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub upstream: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    /// The status entries as Git printed them, without the `# branch` headers; a forced removal compares it
    /// with a fresh read so it never deletes changes that were not shown.
    pub status_fingerprint: String,
    /// Why this worktree could not be read (its folder is missing, or Git failed).
    pub error: Option<String>,
}

#[cfg(test)]
mod worktree_tests {
    use super::Worktree;

    fn at(path: &str, lock_reason: Option<&str>) -> Worktree {
        Worktree { path: path.to_string(), lock_reason: lock_reason.map(str::to_string), ..Default::default() }
    }

    #[test]
    fn agent_is_guessed_from_folder_or_lock_reason() {
        assert_eq!(at("/Users/me/repo/.claude/worktrees/x", None).agent(), Some("Claude"));
        assert_eq!(at("C:\\Users\\me\\repo\\.claude\\worktrees\\x", None).agent(), Some("Claude"));
        assert_eq!(at("/tmp/elsewhere", Some("claude agent working")).agent(), Some("Claude"));
        assert_eq!(at("/Users/me/repo/.codex/worktrees/x", None).agent(), Some("Codex"));
        assert_eq!(at("/Users/me/repo/.cursor/worktrees/x", None).agent(), Some("Cursor"));
        assert_eq!(at("/Users/me/repo/feature", Some("pinned by hand")).agent(), None);
        assert_eq!(at("/Users/me/repo/feature", None).agent(), None);
    }

    #[test]
    fn agent_comes_from_the_task_record_first() {
        let mut worktree = at("/Users/me/repo/feature", None);
        assert_eq!(worktree.agent(), None);
        worktree.agent_task = Some(crate::agents::AgentTask { agent: crate::agents::AgentKind::Cursor, ..Default::default() });
        assert_eq!(worktree.agent(), Some("Cursor"));
        // The record wins over a folder guess.
        let mut guessed = at("/Users/me/repo/.claude/worktrees/x", None);
        guessed.agent_task = Some(crate::agents::AgentTask { agent: crate::agents::AgentKind::Codex, ..Default::default() });
        assert_eq!(guessed.agent(), Some("Codex"));
    }

    #[test]
    fn folder_name_handles_both_separators() {
        assert_eq!(at("/a/b/feature/", None).folder_name(), "feature");
        assert_eq!(at("C:\\repos\\feature", None).folder_name(), "feature");
        assert_eq!(at("feature", None).folder_name(), "feature");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Operation {
    pub fn name(self) -> &'static str {
        match self {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    pub fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

/// How a merge combines a branch into the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeStyle {
    /// Git decides, following the repository's `merge.ff` setting. A branch that is strictly
    /// ahead is fast-forwarded when that is possible.
    #[default]
    Default,
    /// Always make a merge commit (`--no-ff`), even when the branch could move forward.
    NoFastForward,
    /// Put the incoming changes in the index without committing or recording a merge
    /// (`--squash`). HEAD does not move.
    Squash,
}

/// Which branches the commit graph's history covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryScope {
    /// Every branch, tag, and remote-tracking branch.
    #[default]
    All,
    /// Local branches, and HEAD even when it is detached.
    Local,
    /// HEAD and its upstream, if it has one.
    Current,
}

/// Narrows the commit history to the commits by an author and the commits that touch a path.
/// A blank field does not filter. Both fields are trimmed when they are used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    /// Matched as plain text, without regard to case, against the author's name or email.
    pub author: String,
    /// A repository-relative file or folder, matched as `git log -- <path>` matches it.
    pub path: String,
}

impl HistoryFilter {
    /// The author text to match, or `None` when the author field is blank.
    pub fn author_text(&self) -> Option<&str> {
        Some(self.author.trim()).filter(|text| !text.is_empty())
    }

    /// The repository-relative path to match, without a leading `./` or surrounding slashes, or
    /// `None` when the path field is blank.
    pub fn path_text(&self) -> Option<&str> {
        let text = self.path.trim().trim_start_matches("./").trim_matches('/');
        Some(text).filter(|text| !text.is_empty())
    }

    /// Whether neither field filters the history.
    pub fn is_empty(&self) -> bool {
        self.author_text().is_none() && self.path_text().is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub root_path: String,
    pub name: String,
    pub current_branch: String,
    pub status: Vec<StatusEntry>,
    pub branches: Vec<Branch>,
    pub commits: Vec<Commit>,
    pub remotes: Vec<String>,
    pub remote_fetch_addresses: BTreeMap<String, Vec<String>>,
    pub remote_push_addresses: BTreeMap<String, Vec<String>>,
    pub stashes: Vec<Stash>,
    pub operation: Option<Operation>,
    /// Whether the operation is a rebase stopped at an `edit` commit, waiting for changes to be
    /// staged before Continue.
    pub rebase_stopped_for_edit: bool,
    pub has_more_commits: bool,
    pub tags: Vec<String>,
    pub tag_tips: BTreeMap<String, String>,
    pub upstream: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub head_hash: Option<String>,
    pub worktrees: Vec<Worktree>,
    /// Whether Git is bisecting in this checkout, read from its `BISECT_START` file. Git writes
    /// that file only while a bisect runs, so the bisect status is read only when it is set.
    pub bisecting: bool,
    /// Whether the checkout has a `.gitmodules` file at its root. A submodule's gitlink can exist
    /// without one, but such a repository is rare, and its submodules are not listed.
    pub has_gitmodules: bool,
    /// This checkout's own Git directory, as an absolute path. A quick refresh reads the
    /// unfinished operation from it; absent for a snapshot that was not loaded from Git.
    pub absolute_git_dir: Option<PathBuf>,
    /// The conflicted files that Git resolved from a resolution recorded earlier. Their working
    /// files hold that resolution, and they are still unmerged until staged.
    pub reused_resolutions: Vec<String>,
}

impl Snapshot {
    pub fn staged_count(&self) -> usize {
        self.status.iter().filter(|entry| entry.is_staged()).count()
    }

    pub fn unstaged_count(&self) -> usize {
        self.status.iter().filter(|entry| entry.is_unstaged()).count()
    }

    pub fn current(&self) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.is_current)
    }

    /// Whether HEAD is on a named branch, rather than detached or unborn.
    pub fn is_on_branch(&self) -> bool {
        self.current().is_some_and(|branch| !branch.is_detached())
    }
}

/// The checkout's branch, HEAD, and unfinished operation, read together so an action can
/// confirm it still applies to the checkout it was chosen for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutState {
    pub current_branch: String,
    pub head_hash: Option<String>,
    pub operation: Option<Operation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    CommandFailed {
        command: String,
        message: String,
    },
    /// A commit hook refused the commit. `output` is what Git printed, including the hook's own words.
    HookRejected {
        command: String,
        output: String,
    },
    /// Git could not sign the commit. `output` is Git's own explanation of the signing failure.
    SigningRejected {
        command: String,
        output: String,
    },
    EmptyBranchName,
    EmptyCommitMessage,
    GitNotFound,
}

/// The notice for a commit Git could not sign, followed by Git's explanation as the detail.
pub const COMMIT_NOT_SIGNED: &str = "The commit could not be signed. Check your signing setup, or untick Sign this commit.";

impl GitError {
    pub fn failed(command: impl Into<String>, message: impl Into<String>) -> Self {
        GitError::CommandFailed { command: command.into(), message: message.into() }
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::CommandFailed { command, message } => write!(f, "Git could not run `{command}`: {message}"),
            GitError::HookRejected { command, output } => write!(f, "A Git hook refused `{command}`: {output}"),
            GitError::SigningRejected { output, .. } => write!(f, "{COMMIT_NOT_SIGNED} {output}"),
            GitError::EmptyBranchName => write!(f, "Branch name cannot be empty."),
            GitError::EmptyCommitMessage => write!(f, "Commit message cannot be empty."),
            GitError::GitNotFound => write!(f, "Git was not found. Install Git and make sure it is on your PATH."),
        }
    }
}

impl std::error::Error for GitError {}

pub type Result<T> = std::result::Result<T, GitError>;

pub fn short(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}
