use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nicegit_core::diff::DiffRequest;
use nicegit_core::external::ExternalTools;
use nicegit_core::graph::{layout, layout_with_working_tree, GraphRow};
use nicegit_core::models::short;
use nicegit_core::undo::{DiscardUndo, UndoMode, UndoStep};
use nicegit_core::{Branch, GitClient, GitError, PullStrategy, Snapshot, Stash, StatusEntry};

use crate::autosnapshot::{self, RETRY, SETTLE};
use crate::diff_view::DiffContent;
use crate::i18n::{tr, tr_count, tr_fmt, Locale};
use crate::notifications::FinishedWork;
use crate::settings::{Draft, Settings, STORAGE_KEY};
use crate::theme;
use crate::tools::{Ctx, Request, Task, ToolWindow};
use crate::ui::dialogs::{Dialog, Pending};
use crate::worker::{ActionResult, Message, Worker};

pub const PAGE: usize = 500;
const AUTO_REFRESH: Duration = Duration::from_secs(30);
/// How often the current branch's pull request status is read again while the window is focused.
const PR_STATUS_INTERVAL: Duration = Duration::from_secs(5 * 60);
const WATCH_DEBOUNCE: Duration = Duration::from_millis(400);
/// The repositories whose submodules a refresh listed, so tests can tell whether a listing ran.
#[cfg(test)]
pub static SUBMODULE_LISTINGS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub struct Notice {
    pub text: String,
    pub is_error: bool,
    /// An action the message offers as a button, such as pulling after a rejected push.
    pub action: Option<NoticeAction>,
    /// Git's own words, when the message explains them more plainly; shown in its tooltip.
    pub detail: Option<String>,
}

/// A plainer explanation of an everyday mistake Git reports in its own terms: a name it will not
/// accept or that is taken, or a folder that is not empty. `None` for any other error.
pub fn naming_problem(error: &str) -> Option<&'static str> {
    let lower = error.to_lowercase();
    if lower.contains("is not a valid branch name") || lower.contains("is not a valid tag name") || lower.contains("not a valid ref name") {
        Some(tr(
            "That name cannot be used. Names cannot contain spaces, \"..\", \"~\", \"^\", \":\", \"?\", \"*\", or \"[\", or end with \".lock\" or \"/\".",
        ))
    } else if lower.contains("a branch named") && lower.contains("already exists") {
        Some(tr("A branch with that name already exists. Choose another name, or check out the existing branch."))
    } else if lower.contains("tag") && lower.contains("already exists") {
        Some(tr("A tag with that name already exists. Choose another name, or delete the old tag first."))
    } else if lower.contains("already exists and is not an empty directory") {
        Some(tr("That folder already has files in it. Choose a new or empty folder."))
    } else if lower.contains("would clobber existing tag") {
        Some(tr("A tag on the remote points somewhere else than your tag of the same name, so Git would not replace yours."))
    } else {
        None
    }
}

/// A plainer explanation of a remote failing to answer or refusing a sign-in, from Git's own
/// words; `None` for any other error.
pub fn remote_problem(error: &str) -> Option<&'static str> {
    let lower = error.to_lowercase();
    let any = |signs: &[&str]| signs.iter().any(|sign| lower.contains(sign));
    if any(&["permission denied (publickey", "host key verification failed"]) {
        Some(tr("The remote did not accept your SSH key. Check that your key is added to your account and loaded in ssh-agent."))
    } else if any(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "invalid username or password",
        "returned error: 403",
    ]) {
        Some(tr(
            "The remote did not accept your sign-in. For HTTPS, sign in through a credential helper (gh auth login sets one up for GitHub); for SSH, check your key.",
        ))
    } else if any(&[
        "could not resolve host",
        "connection timed out",
        "failed to connect",
        "network is unreachable",
        "connection refused",
        "operation timed out",
    ]) {
        Some(tr("The remote could not be reached. Check your internet connection, and that the remote's address is right."))
    } else if any(&["repository not found", "does not appear to be a git repository"]) {
        Some(tr("The remote repository was not found, or your account cannot see it. Check its address and your access."))
    } else {
        None
    }
}

/// What a message's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeAction {
    /// Fetch, then offer to merge the upstream's commits or rebase onto them.
    Integrate,
    /// Open Repository Settings, where the commit identity is set.
    SetIdentity,
    /// Open the stash dialog, to set uncommitted changes aside.
    Stash,
    /// Open this web address in the browser. Only `https://` addresses open.
    OpenUrl(String),
    /// Make the commit again with Git hooks skipped, after a hook stopped it.
    CommitWithoutHooks(HookRetry),
    /// Apply the stash's changes on top of the changes that would have been overwritten, after
    /// Git's own apply or pop refused. With `drop_after`, the stash is removed once they apply.
    ApplyIntoChanges { stash: Stash, drop_after: bool },
}

/// The stash, and whether it is popped, for an apply or pop action's label ("Apply stash@{0}" or
/// "Pop stash@{0}"), so a refusal can offer to apply it into the changes instead.
pub fn stash_replay_label(label: &str) -> Option<(String, bool)> {
    let (reference, drop_after) = match label.strip_prefix("Pop ") {
        Some(reference) => (reference, true),
        None => (label.strip_prefix("Apply ")?, false),
    };
    reference.starts_with("stash@{").then(|| (reference.to_string(), drop_after))
}

/// The files Git says would be overwritten, one per line after its message, or a general word.
pub fn overwritten_files(error: &str) -> String {
    let files: Vec<&str> =
        error.lines().filter_map(|line| line.strip_prefix('\t')).map(str::trim).filter(|file| !file.is_empty()).collect();
    if files.is_empty() {
        tr("your files").to_string()
    } else {
        files.join(", ")
    }
}

/// Which commit a Git hook stopped, so it can be made again with hooks skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookCommit {
    Commit,
    Amend,
    CommitAndPush,
}

/// The branch and HEAD a stopped commit was made on. Nothing was committed, so the retry must
/// find the checkout unchanged before it commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookRetry {
    pub kind: HookCommit,
    pub branch: String,
    pub head: Option<String>,
    /// The signing choice the stopped commit was sent with, so the retry keeps it.
    pub sign: Option<bool>,
}

/// Whether Git stopped because uncommitted changes would be overwritten.
pub fn blocked_by_local_changes(error: &str) -> bool {
    error.contains("would be overwritten by") || error.contains("Please commit your changes or stash them")
}

/// Whether Git refused to continue an operation because unstaged changes remain. Continuing a
/// rebase stopped at an edit needs its changes staged, so unstaged ones block it.
pub fn blocked_by_unstaged_changes(error: &str) -> bool {
    error.contains("You have unstaged changes")
}

/// Whether Git refused to commit because it does not know who is committing.
pub fn needs_identity(error: &str) -> bool {
    ["Please tell me who you are", "empty ident name", "unable to auto-detect email address"].iter().any(|sign| error.contains(sign))
}

/// Whether a push failed because the remote has commits the branch does not, so pulling them
/// first would let it through.
pub fn push_needs_pull(error: &str) -> bool {
    ["non-fast-forward", "fetch first", "tip of your current branch is behind"].iter().any(|sign| error.contains(sign))
}

/// Whether a pull was refused because the branch and its upstream have both moved on, so a
/// fast-forward cannot move the branch forward. Git words this "Not possible to fast-forward",
/// and older versions wrote "fast forward" without the hyphen.
pub fn pull_needs_integration(error: &str) -> bool {
    ["Not possible to fast-forward", "Not possible to fast forward"].iter().any(|sign| error.contains(sign))
}

/// Whether a force push was refused by its lease: the remote branch no longer has the tip the
/// user last saw, so Git would have replaced commits nobody has reviewed. Git marks exactly this
/// refusal "stale info"; a server hook's "[remote rejected]" is a different problem.
pub fn lease_was_refused(error: &str) -> bool {
    error.contains("(stale info)")
}

/// What is selected. A commit or stash's `file` is the one file shown from it, or `None` for all.
#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    None,
    WorkingTree,
    Change {
        entry: StatusEntry,
        staged: bool,
    },
    Commit {
        hash: String,
        file: Option<String>,
    },
    /// A file as it was at a commit, shown read-only from the commit inspector's All files view.
    CommitFile {
        hash: String,
        path: String,
    },
    Stash {
        hash: String,
        file: Option<String>,
    },
}

/// An action that can be undone, with the words to describe it.
#[derive(Clone)]
pub struct HistoryEntry {
    pub title: String,
    /// What the action was done to, such as the commit's summary or the branch's name, when known.
    pub detail: Option<String>,
    pub step: UndoStep,
}

/// The summary line of a commit message, or `None` when the message starts blank.
pub fn summary_of(message: &str) -> Option<String> {
    let line = message.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

impl HistoryEntry {
    /// Branch moves apply only while that branch is checked out; other steps always apply.
    pub fn applies_to(&self, branch: &str) -> bool {
        match &self.step {
            UndoStep::BranchMove { branch: moved, .. } => moved == branch,
            _ => true,
        }
    }
}

/// Lines added and removed in each file, by path.
pub type FileLineCounts = std::collections::HashMap<String, nicegit_core::line_counts::LineCount>;

/// A tag's details and signature as read for its sidebar hover text, with the tip they were read for.
/// The details are `None` for a lightweight tag, and the signature is `None` unless the tag is signed.
pub type TagDetailsRead =
    (String, Task<nicegit_core::Result<(Option<nicegit_core::TagDetails>, Option<nicegit_core::signature::CommitSignature>)>>);

/// The [`egui::Id`] under which egui keeps the state of the side or bottom panel `name` in the main
/// layout. egui 0.37 derives a panel's id from its parent `Ui`'s scope, and the main layout's
/// parent is the viewport's root `Ui`.
pub fn panel_id(ctx: &egui::Context, name: &str) -> egui::Id {
    ctx.viewport_id().root_ui_id().with_salt(egui::IdSalt::new(name))
}

/// Returns every side and bottom panel to its default width, a share of the window.
pub fn restore_panel_widths(ctx: &egui::Context) {
    let ids: Vec<egui::Id> = ["repositories", "sidebar", "changes", "terminal"].into_iter().map(|name| panel_id(ctx, name)).collect();
    ctx.data_mut(|data| {
        for id in ids {
            data.remove::<egui::containers::panel::PanelState>(id);
        }
    });
}

/// The smallest and largest interface sizes Settings offers.
pub const MIN_ZOOM: f32 = 0.6;
pub const MAX_ZOOM: f32 = 2.0;

/// The busy label of a fetch NiceGit starts on its own; its result is reported quietly.
pub const BACKGROUND_FETCH: &str = "Fetching in the background";
/// The start of the busy label of a fetch of one remote, which is followed by the remote's name.
pub const REMOTE_FETCH_PREFIX: &str = "Fetch ";
/// How long after a repository opens its first background fetch waits.
const FIRST_FETCH_DELAY: Duration = Duration::from_secs(30);

/// The most recorded actions Undo steps back through; older ones are dropped.
pub const MAX_UNDO_STEPS: usize = 20;

/// What a finished action recorded for undo, handed from the background thread.
pub enum Recorded {
    /// An ordinary action: it can be undone, and ends any chain of redo steps.
    Step(HistoryEntry),
    /// The inverse of an undo, which Redo can apply.
    Redo(HistoryEntry),
    /// The inverse of a redo, which Undo can apply. The rest of the redo steps stay.
    Undo(HistoryEntry),
    /// A step that could not be applied, from Undo (`redo` false) or Redo (`redo` true).
    HistoryFailed {
        redo: bool,
    },
    Discard(DiscardUndo),
    /// A squash merge's suggested summary, filled into the commit box when the box is empty.
    SquashSummary(String),
}

/// Pushes onto a history stack, dropping the oldest entries past the cap.
fn push_capped(stack: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
    stack.push(entry);
    let excess = stack.len().saturating_sub(MAX_UNDO_STEPS);
    stack.drain(..excess);
}

pub type RecordSlot = Arc<Mutex<Option<Recorded>>>;

/// A commit's tree for the All files view: listed once in the background, then indexed for the
/// folder tree when the listing arrives.
pub struct CommitTree {
    pub hash: String,
    pub listing: Task<nicegit_core::Result<nicegit_core::commit_tree::TreeListing>>,
    pub index: Option<Arc<crate::ui::commit_tree::TreeIndex>>,
}

/// One open repository tab.
pub struct Repo {
    pub desk: crate::ui::desk::Desk,
    pub path: PathBuf,
    /// Shared so the Changes panel can hold it while drawing, without copying the whole snapshot.
    pub snapshot: Option<Arc<Snapshot>>,
    /// The Changes panel's sorted and filtered file lists and folder trees, rebuilt only when the
    /// snapshot, the filter, or the file view changes.
    pub(crate) change_lists: Option<Arc<crate::ui::changes::ChangeLists>>,
    pub error: Option<String>,
    pub rows: Vec<GraphRow>,
    pub lanes: usize,
    pub history_limit: usize,
    pub generation: u64,
    pub loading: bool,
    pub last_load: Instant,
    /// When the next background fetch is due.
    pub next_fetch: Instant,
    /// When a watched working file last changed, while no snapshot has saved that change yet.
    pub snapshot_changed_at: Option<Instant>,
    /// When the repository was last snapshotted, by the timer or before an action.
    pub snapshot_saved_at: Option<Instant>,
    /// When the repository was last fetched, by hand or in the background.
    pub last_fetched: Option<Instant>,
    /// Why the last background fetch failed, shown quietly in the status bar.
    pub fetch_problem: Option<String>,
    pub selection: Selection,
    /// Commits chosen together with Command/Ctrl-click, for cherry-picking several.
    pub marked: BTreeSet<String>,
    /// A commit marked for comparison with another.
    pub compare_base: Option<String>,
    pub commit_files: Vec<(String, String)>,
    /// The files of the selected stash, with that stash's hash, once listed or when listing failed.
    pub stash_files: Option<(String, Result<Vec<nicegit_core::StashFile>, String>)>,
    pub details: Option<Task<nicegit_core::Result<nicegit_core::client::CommitDetails>>>,
    /// A commit's message read in the background for the commit menu's Copy submenu, copied
    /// once it arrives.
    pub message_copy: Option<Task<nicegit_core::Result<nicegit_core::client::CommitDetails>>>,
    pub diff: Option<DiffContent>,
    pub diff_loading: bool,
    pub diff_generation: u64,
    /// The selected change prepared for staging individual lines. On a refresh of the same file
    /// and side, the previous review stays until its replacement arrives.
    pub review: Option<Task<nicegit_core::Result<nicegit_core::staging::FileReview>>>,
    /// Whether `review` is still waiting for its replacement.
    pub review_loading: bool,
    /// Each shown diff line's place in the review's full-file diff, once both have loaded:
    /// `Some(None)` when they do not match, so lines cannot be staged one by one.
    pub line_map: Option<Option<std::sync::Arc<Vec<Option<usize>>>>>,
    pub diff_options: crate::diff_view::DiffOptions,
    pub draft: Draft,
    /// The message of a commit being made, put back in the commit box if the commit fails.
    pub sent_draft: Option<Draft>,
    pub draft_key: Option<String>,
    pub amend: bool,
    /// Whether the next commit, amend, or push skips Git hooks. Set from the commit box's options
    /// menu and cleared once a commit is sent, so it is not remembered between commits.
    pub skip_hooks: bool,
    /// The Sign this commit choice for the next commit, amend, or push. `None` follows
    /// `commit.gpgSign`. Cleared once a commit is sent, like `skip_hooks`.
    pub sign_override: Option<bool>,
    /// The signing choice of the commit last sent, kept so a notice that retries it can make the
    /// same choice again.
    pub sent_sign: Option<bool>,
    /// The repository's signing setup, read once per load. `None` until the read arrives.
    pub signing: Option<nicegit_core::client::SigningSetup>,
    /// The stacks among the local branches, and the branches outdated by the checked-out branch, read
    /// in the background when the branch tips change (see `ui::stacks`).
    pub stack_read: Option<Task<crate::ui::stacks::StackRead>>,
    pub stack_key: Option<crate::ui::stacks::StackKey>,
    /// The live status of each linked worktree, read in the background for the checked-out repository
    /// only (see `ui::worktree_status`). A failed read keeps the last good list.
    pub worktree_read: Option<Task<nicegit_core::Result<Vec<nicegit_core::WorktreeSummary>>>>,
    pub worktree_summaries: Vec<nicegit_core::WorktreeSummary>,
    /// When the last worktree read started, so the status refreshes at most every few seconds.
    pub worktree_read_at: Option<Instant>,
    /// Set when a snapshot arrived while a read was running or had just started; another read
    /// follows soon after.
    pub worktree_read_wanted: bool,
    pub stacks: Vec<nicegit_core::stack::Stack>,
    pub outdated: Option<crate::ui::stacks::Outdated>,
    /// The outdated branches the person dismissed, by the checked-out branch and its tip.
    pub outdated_dismissed: Option<(String, String)>,
    /// The signing setup being read in the background.
    pub signing_read: Option<Task<nicegit_core::client::SigningSetup>>,
    /// Whether the checkout is shallow or limited to some folders, as last read. The Repository
    /// menu offers its fetch and show-all items only when these apply.
    pub shape: Option<nicegit_core::client::RepositoryShape>,
    /// The shape being read in the background. Each load replaces it, so the newest read wins.
    pub shape_read: Option<Task<nicegit_core::client::RepositoryShape>>,
    /// The Git name and email commits use here, as Git reads them: read with each snapshot, and
    /// empty for a field that is not set.
    pub identity: Option<(String, String)>,
    /// The identity being read in the background.
    pub identity_read: Option<Task<(String, String)>>,
    /// The check of the repository's own settings for programs, while it runs. Git runs those
    /// programs during reads, so the check comes before the first read (see `trust`).
    pub trust_task: Option<Task<Result<Vec<nicegit_core::repo_trust::RiskySetting>, GitError>>>,
    /// The settings that run programs, while the person has yet to answer whether to trust them.
    pub trust_risky: Option<Vec<nicegit_core::repo_trust::RiskySetting>>,
    /// Whether the load that waits for trust was a deliberate one.
    pub trust_deliberate: bool,
    pub commit_filter: String,
    /// The Author and Path filters the history is narrowed by. Kept in memory for this repository
    /// only, so it is not saved across restarts.
    pub history_filter: nicegit_core::HistoryFilter,
    /// The filter fields as typed in the Filter menu, while they differ from `history_filter` and
    /// the menu has not been applied. `None` when the menu shows `history_filter`.
    pub filter_draft: Option<nicegit_core::HistoryFilter>,
    pub branch_filter: String,
    /// Local branches chosen with Command/Ctrl-click in the sidebar, as shown when chosen, for deleting
    /// several at once. Cleared by a plain click, Escape, or a deletion.
    pub selected_branches: Vec<Branch>,
    /// Text that narrows the Add trailers menu's list of co-authors. Not saved.
    pub trailer_filter: String,
    /// The Git name and email, read while the Add trailers menu is open and cleared when it closes.
    pub trailer_identity: Option<(String, String)>,
    /// Recorded actions Undo steps back through, newest last (at most `MAX_UNDO_STEPS`).
    pub undo: Vec<HistoryEntry>,
    /// Undone actions Redo steps forward through, newest last.
    pub redo: Vec<HistoryEntry>,
    /// A discard that can be reversed while the file is unchanged since.
    /// The last discards that can be reversed, newest last (at most 20).
    pub discard_undo: Vec<DiscardUndo>,
    pub scroll_to_selection: bool,
    /// Counts down the frames until the row an arrow key selected takes keyboard focus, so a screen
    /// reader announces it. An arrow key sets it to 2; each frame lowers it by one.
    pub focus_row_in: u8,
    /// A bisect in progress, read after each refresh.
    pub bisect: Option<Task<Option<nicegit_core::bisect::BisectStatus>>>,
    /// Submodules recorded in the index, read after each refresh.
    pub submodules: Option<Task<Vec<nicegit_core::submodule::Submodule>>>,
    /// Lines added and removed in each changed file, read after each refresh.
    pub line_counts: Option<Task<Option<nicegit_core::line_counts::LineCounts>>>,
    /// The diff and merge tools the configuration names, read on deliberate loads and the first load.
    pub external_tools: Option<Task<ExternalTools>>,
    /// Both versions of an image file whose change is open, read alongside its diff.
    pub image_preview: Option<Task<Result<crate::tools::compare::ImagePair, String>>>,
    /// The open image's versions, uploaded for drawing once read.
    pub image_textures: Option<crate::tools::compare::Textures>,
    /// The swipe divider and onion skin opacity for the open image.
    pub image_controls: crate::tools::image_diff::ImageControls,
    /// Each local branch's distance from its upstream, read after each refresh.
    pub branch_tracking: Option<Task<Option<std::collections::HashMap<String, nicegit_core::parsers::Tracking>>>>,
    /// Lines added and removed in each file of the selected commit, with that commit's hash.
    pub commit_line_counts: Option<(String, Task<Option<FileLineCounts>>)>,
    /// Whether the commit inspector lists every file in the commit's tree rather than its changes.
    pub inspector_all_files: bool,
    /// The tree of the commit the All files view last showed, listed once in the background.
    pub commit_tree: Option<CommitTree>,
    /// The file shown in place of the history, read in the background.
    pub commit_contents: Option<Task<nicegit_core::Result<nicegit_core::commit_tree::FileView>>>,
    /// Whether each path is stored with Git LFS, read when its file menu first opens. Cleared on
    /// each repository refresh, since a change to `.gitattributes` changes the answer.
    pub lfs_paths: std::collections::HashMap<String, Task<nicegit_core::Result<bool>>>,
    /// Text that narrows the Changes panel's lists to matching paths.
    pub change_filter: String,
    /// Pull requests and issues loaded into the sidebar, in that order.
    pub github: [Option<crate::ui::github_section::GitHubList>; 2],
    /// The checkout's commit template being read in the background, with that checkout's draft
    /// key. Its message fills the draft when it arrives, if the draft is still empty.
    pub template_read: Option<(String, Task<Option<String>>)>,
    /// The draft last filled from `commit.template`. The commit box labels it while it is unchanged.
    pub draft_from_template: Option<Draft>,
    /// Each tag's details for its sidebar hover text, by tag name. A refresh drops the entries
    /// whose tip has moved or whose tag is gone.
    pub tag_details: std::collections::HashMap<String, TagDetailsRead>,
    /// The current branch's pull request and its checks, read through gh, with the branch it was
    /// read for. The status bar shows it only while the checkout is still on that branch.
    pub pr_status: Option<(String, crate::ui::pull_request::PrStatusRead)>,
    /// When the pull request status was last asked for. `None` asks again at the next snapshot.
    pub pr_checked_at: Option<Instant>,
    /// The open pull or merge requests of this repository's remote, read through gh or glab, for the
    /// branch checks on the graph and sidebar. The read keeps its previous answer while it runs.
    pub open_requests: Option<crate::ui::branch_checks::OpenRequestsRead>,
    /// When the open requests were last asked for. `None` asks again at the next frame when quiet.
    pub open_requests_at: Option<Instant>,
    /// The tips that `branch_tracking` was read for. While a refresh leaves them unchanged, the
    /// read is not repeated.
    pub branch_tracking_key: Option<TrackingKey>,
    /// How many branch tracking reads have started, for tests.
    #[cfg(test)]
    pub branch_tracking_reads: usize,
}

/// Each local branch that has an upstream, with the tips its ahead and behind counts depend on:
/// the branch's name and tip, the upstream's full ref, and that ref's tip. The tip is `None` when
/// the snapshot does not list the upstream, as when it was deleted. Sorted by branch name.
pub type TrackingKey = Vec<(String, String, String, Option<String>)>;

/// The tracking key for a snapshot. Two snapshots with the same key give the same ahead and
/// behind counts, so the counts need reading again only when the key changes.
pub fn tracking_key(snapshot: &Snapshot) -> TrackingKey {
    // Remote branches are named `remotes/origin/x`, so their full ref is `refs/remotes/origin/x`.
    let tips: std::collections::HashMap<String, &str> = snapshot
        .branches
        .iter()
        .map(|branch| {
            let reference = if branch.is_remote { format!("refs/{}", branch.name) } else { format!("refs/heads/{}", branch.name) };
            (reference, branch.tip.as_str())
        })
        .collect();
    let mut key: TrackingKey = snapshot
        .branches
        .iter()
        .filter(|branch| !branch.is_remote)
        .filter_map(|branch| {
            let upstream = branch.upstream.as_ref()?;
            let upstream_tip = tips.get(upstream.as_str()).map(|tip| (*tip).to_string());
            Some((branch.name.clone(), branch.tip.clone(), upstream.clone(), upstream_tip))
        })
        .collect();
    key.sort();
    key
}

impl Repo {
    /// Whether the draft is the commit template exactly as it was filled in. It is not committed
    /// or saved as a draft until it is edited, as Git refuses an unedited template.
    pub fn draft_is_untouched_template(&self) -> bool {
        self.draft_from_template.as_ref() == Some(&self.draft)
    }

    /// Records an action Undo can reverse. It ends any chain of redo steps, as they no longer
    /// follow from the repository's state.
    pub fn record_step(&mut self, entry: HistoryEntry) {
        self.redo.clear();
        push_capped(&mut self.undo, entry);
    }

    /// Records the inverse of an undo, for Redo to apply.
    pub fn push_redo(&mut self, entry: HistoryEntry) {
        push_capped(&mut self.redo, entry);
    }

    /// Records the inverse of a redo, for Undo to apply. Redo steps not yet applied stay.
    pub fn push_undo_keep_redo(&mut self, entry: HistoryEntry) {
        push_capped(&mut self.undo, entry);
    }

    /// Takes the newest step Undo would apply.
    pub fn pop_undo(&mut self) -> Option<HistoryEntry> {
        self.undo.pop()
    }

    /// Takes the newest step Redo would apply.
    pub fn pop_redo(&mut self) -> Option<HistoryEntry> {
        self.redo.pop()
    }

    /// Drops the rest of the stack a step failed on. Its older steps assume the state the failed
    /// step would have produced, so they cannot apply in order. Returns whether any were dropped.
    pub fn clear_on_failure(&mut self, redo: bool) -> bool {
        let stack = if redo { &mut self.redo } else { &mut self.undo };
        let cleared = !stack.is_empty();
        stack.clear();
        cleared
    }

    /// Whether the repository waits for the person to trust its settings before it is read.
    pub fn awaiting_trust(&self) -> bool {
        self.trust_task.is_some() || self.trust_risky.is_some()
    }

    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            snapshot: None,
            change_lists: None,
            desk: Default::default(),
            error: None,
            rows: Vec::new(),
            lanes: 1,
            history_limit: PAGE,
            generation: 0,
            loading: false,
            last_load: Instant::now(),
            // Soon after opening, rather than at once, so opening stays quick.
            next_fetch: Instant::now() + FIRST_FETCH_DELAY,
            snapshot_changed_at: None,
            snapshot_saved_at: None,
            last_fetched: None,
            fetch_problem: None,
            selection: Selection::None,
            marked: BTreeSet::new(),
            compare_base: None,
            commit_files: Vec::new(),
            stash_files: None,
            details: None,
            message_copy: None,
            diff: None,
            diff_loading: false,
            diff_generation: 0,
            review: None,
            review_loading: false,
            line_map: None,
            diff_options: crate::diff_view::DiffOptions::default(),
            draft: Draft::default(),
            sent_draft: None,
            draft_key: None,
            amend: false,
            skip_hooks: false,
            sign_override: None,
            sent_sign: None,
            signing: None,
            signing_read: None,
            stack_read: None,
            stack_key: None,
            worktree_read: None,
            worktree_summaries: Vec::new(),
            worktree_read_at: None,
            worktree_read_wanted: false,
            stacks: Vec::new(),
            outdated: None,
            outdated_dismissed: None,
            shape: None,
            shape_read: None,
            identity: None,
            identity_read: None,
            trust_task: None,
            trust_risky: None,
            trust_deliberate: false,
            commit_filter: String::new(),
            history_filter: nicegit_core::HistoryFilter::default(),
            filter_draft: None,
            branch_filter: String::new(),
            selected_branches: Vec::new(),
            trailer_filter: String::new(),
            trailer_identity: None,
            undo: Vec::new(),
            redo: Vec::new(),
            discard_undo: Vec::new(),
            scroll_to_selection: false,
            focus_row_in: 0,
            bisect: None,
            submodules: None,
            line_counts: None,
            external_tools: None,
            change_filter: String::new(),
            commit_line_counts: None,
            inspector_all_files: false,
            commit_tree: None,
            commit_contents: None,
            lfs_paths: std::collections::HashMap::new(),
            branch_tracking: None,
            image_preview: None,
            image_textures: None,
            image_controls: Default::default(),
            github: [None, None],
            template_read: None,
            draft_from_template: None,
            tag_details: std::collections::HashMap::new(),
            pr_status: None,
            pr_checked_at: None,
            open_requests: None,
            open_requests_at: None,
            branch_tracking_key: None,
            #[cfg(test)]
            branch_tracking_reads: 0,
        }
    }

    pub fn name(&self) -> String {
        self.snapshot
            .as_ref()
            .map(|s| s.name.clone())
            .or_else(|| self.path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| self.path.display().to_string())
    }

    pub fn dirty(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| !s.status.is_empty())
    }

    /// The commit shown in graph row `index`, or None for the working tree row.
    pub fn commit_at(&self, index: usize) -> Option<&nicegit_core::Commit> {
        let snapshot = self.snapshot.as_ref()?;
        let offset = usize::from(self.dirty());
        if index < offset {
            None
        } else {
            snapshot.commits.get(index - offset)
        }
    }
}

pub struct NiceGitApp {
    pub mission: crate::mission::Mission,
    /// Start-up, switch, and action timings, printed when NICEGIT_TIMING is set.
    pub timings: crate::timing::Timings,
    pub worker: Worker,
    pub repos: Vec<Repo>,
    pub active: usize,
    pub settings: Settings,
    pub busy: Option<String>,
    pub notice: Option<Notice>,
    /// The text of the error notice whose details are open above the status bar. A new notice
    /// has different text, so its details start closed.
    pub expanded_notice: Option<String>,
    pub dialog: Option<Dialog>,
    pub tools: Vec<Box<dyn ToolWindow>>,
    pub palette: Option<crate::ui::palette::PaletteState>,
    /// The Go to file finder over the active repository's tracked files, while it is open.
    pub go_to_file: Option<crate::ui::go_to_file::GoToFile>,
    pub show_settings: bool,
    /// A system font for the active language's characters, being read in the background.
    pub font_load: Option<Receiver<(Locale, Option<Vec<u8>>)>>,
    /// Whether the notice about a missing font has been shown this session.
    pub font_notice_shown: bool,
    pub show_shortcuts: bool,
    /// The Manage workspaces window, while it is open.
    pub show_workspaces: bool,
    /// The Profiles window, while it is open.
    pub show_profiles: bool,
    /// The Profiles window's form for a new or changed profile.
    pub profile_form: crate::ui::profiles::ProfileForm,
    /// The profile whose Delete was pressed once, waiting for the second press.
    pub profile_delete: Option<String>,
    /// The folders this window gave Git a profile identity for.
    pub profile_folders: Vec<PathBuf>,
    /// The profile identity and tabs last given to Git, so it is updated only when they change.
    pub profile_applied: Option<(Option<nicegit_core::runner::ProfileIdentity>, Vec<PathBuf>)>,
    /// The workspace being renamed in Manage workspaces, as its name now and the name typed so far.
    pub workspace_rename: Option<(String, String)>,
    /// Whether the fetch running now should end by offering to merge or rebase onto the upstream.
    pub integrate_after_fetch: bool,
    /// Whether the saved interface size has been applied since launch.
    pub(crate) zoom_applied: bool,
    pub git_missing: bool,
    /// The tip the welcome screen shows, as an index into `ui::tips::TIPS`.
    pub welcome_tip: usize,
    /// The repository path and exit channel of a merge tool that was opened and has not closed yet.
    /// It carries the tool's exit status, or nothing if the tool never started.
    pub merge_tool_exit: Option<(String, Receiver<std::io::Result<ExitStatus>>)>,
    generation: u64,
    pub was_focused: bool,
    /// Returning to the app asks for a refresh, made once nothing is being reviewed or run.
    pub(crate) activation_refresh: bool,
    /// How wide the diff panel was when last shown, so Settings can say whether side by side
    /// is in effect.
    pub(crate) diff_panel_width: Option<f32>,
    watcher: Option<Watch>,
    watched_change: Option<Instant>,
    /// Whether a watched change since the last refresh touched the Git directory, which means a
    /// full load rather than a quick status refresh.
    watched_git_change: bool,
    /// The background snapshot of the active repository being taken, if any.
    pub(crate) snapshot_task: Option<Task<()>>,
    /// Loads started by the interface, counted for the tests: quick status refreshes and full loads.
    #[cfg(test)]
    pub(crate) quick_loads: usize,
    #[cfg(test)]
    pub(crate) full_loads: usize,
    applied_appearance: Option<(theme::Appearance, theme::GraphPalette, theme::ColorTheme, theme::ColorTheme)>,
    /// The old theme's colour and when the change happened, while a theme change fades in.
    theme_fade: Option<(egui::Color32, f64)>,
    pub pending_clone: Option<Task<nicegit_core::Result<PathBuf>>>,
    /// Reading the tags a remote lacks, before the push confirmation opens.
    pub pending_tag_scan: Option<TagScan>,
    /// Reading which dropped commits the checked-out branch already has, before the cherry-pick confirmation opens.
    pub pending_cherry_review: Option<crate::ui::history::CherryReview>,
    /// A cherry-pick waiting for the checkout that a drop on another branch started to finish.
    pub pending_after_checkout: Option<crate::ui::history::AfterCheckout>,
    /// The "From GitHub…" list over the Clone dialog, while it is open.
    pub clone_picker: Option<crate::ui::clone_picker::ClonePicker>,
    /// The Create pull request dialog, while it is open.
    pub pull_request: Option<crate::ui::pull_request::PullRequestDialog>,
    /// A Check out from the Launchpad waiting for its repository to load.
    pub pending_check_out: Option<crate::ui::github_section::PendingCheckOut>,
    /// The `glab` program that GitLab merge requests run through. Tests point it at a missing file.
    pub glab: nicegit_core::gitlab::GlabProgram,
    recorded: RecordSlot,
    /// What the custom action now running reports when it finishes.
    pub custom_outcome: Arc<Mutex<Option<crate::custom_actions::Outcome>>>,
    /// When the action now running started, so its duration can be told when it finishes.
    action_started: Option<Instant>,
    /// The desktop notifications sent, as title and body. Tests read these instead of the
    /// operating system's.
    #[cfg(test)]
    pub sent_notifications: Vec<(String, String)>,
    /// The coding agents the app would have started, as worktree, program and arguments. Tests
    /// read these; no program is started in a test.
    #[cfg(test)]
    pub agent_launches: Vec<(PathBuf, String, Vec<String>)>,
    /// A debug-only light preview that does not touch saved settings.
    pub preview_light: bool,
    /// The terminal panel under the history, when shown.
    pub terminal: Option<crate::tools::terminal::TerminalWindow>,
    fitted_to_monitor: bool,
    /// The check for a newer NiceGit running in the background, if any.
    pub update_check: Option<crate::updates::UpdateCheck>,
    /// What the latest check the person asked for found, shown beside Settings' Check now button.
    pub update_status: Option<crate::updates::UpdateStatus>,
    /// A newer NiceGit being downloaded and installed in the background, if any.
    pub install: Option<crate::install::Install>,
    pub sparkle: crate::sparkle::State,
    pub delivery: crate::install::Delivery,
    pub show_whats_new: bool,
    pub new_version_notice: bool,
    /// A newer NiceGit that is installed and waits for a restart: its version and what it replaced.
    pub installed_update: Option<(String, crate::install::Installed)>,
    /// The Check for updates window, from the Help menu, while it is open.
    pub update_window: Option<crate::updates::UpdateWindow>,
    /// The bottom edge of the toolbar in the last frame, so windows such as Settings open below it.
    pub toolbar_bottom: f32,
    /// The right-click menu of text fields (Cut, Copy, Paste, Select All).
    pub text_menu: crate::ui::text_menu::TextMenu,
    /// The version whose install failed most recently, and why, for that window.
    pub install_failure: Option<(String, String)>,
    /// The function that drafts commit messages. Tests replace it with a stand-in.
    pub drafter: crate::claude::Drafter,
    /// The function that answers a question in Ask AI; tests put in a stand-in.
    pub asker: crate::claude::Asker,
    /// The file that holds the saved Anthropic API key, when there is a settings folder.
    pub key_file: Option<PathBuf>,
    /// The file that holds the saved access tokens of Gitea and Forgejo hosts, when there is a
    /// settings folder. Tokens are read from it when a request is made, and never stored in memory.
    pub forge_token_file: Option<PathBuf>,
    /// A commit message being drafted in the background, if any.
    pub draft_run: Option<crate::ui::ai_draft::DraftRun>,
    /// A finished draft waiting for the person to say whether it replaces the current message.
    pub draft_ready: Option<crate::ui::ai_draft::ReadyDraft>,
    /// What the last draft reported, shown under the commit box.
    pub draft_status: Option<crate::ui::ai_draft::DraftStatus>,
    /// The first-run welcome and tour, while it is running.
    pub onboarding: Option<crate::ui::onboarding::Onboarding>,
    /// The parts of the window the tour points at, recorded by the layout each frame.
    pub tour_targets: crate::ui::onboarding::TourTargets,
    /// Sprig's pictures, decoded on first use.
    pub(crate) sprig: crate::ui::onboarding::SprigImages,
    /// Where the onboarding reads and saves the commit identity instead of ~/.gitconfig, in tests.
    #[cfg(test)]
    pub identity_file: Option<PathBuf>,
    /// The folder the practice repository is made in, in tests.
    #[cfg(test)]
    pub practice_parent: Option<PathBuf>,
}

/// A read of the tags one remote lacks. The repository and the remote's push addresses are
/// the ones shown when the read started.
pub struct TagScan {
    path: PathBuf,
    remote: String,
    addresses: std::collections::BTreeMap<String, Vec<String>>,
    task: Task<nicegit_core::Result<nicegit_core::settings::TagsToPush>>,
}

struct Watch {
    path: PathBuf,
    /// The watched path with symbolic links resolved, as the file system may report events.
    canonical: PathBuf,
    /// Git directories outside the watched folder, as `extra_watch_paths` lists them.
    extra: Vec<PathBuf>,
    /// The shared Git directory of a linked worktree under both spellings, when it is watched
    /// on its own. Only its `packed-refs` and `HEAD` concern this checkout.
    shared: Vec<PathBuf>,
    _watcher: notify::RecommendedWatcher,
    events: Receiver<notify::Result<notify::Event>>,
}

impl NiceGitApp {
    pub fn new(creation: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        crate::timing::report("window and renderer ready", crate::timing::since_start());
        let mut settings: Settings = creation.storage.and_then(|storage| eframe::get_value(storage, STORAGE_KEY)).unwrap_or_default();
        // Repositories deleted or moved since the last run drop out of the recent list.
        settings.forget_missing_recent();
        crate::timing::report("settings read", crate::timing::since_start());
        theme::install_fonts(&creation.egui_ctx);
        crate::timing::report("fonts installed", crate::timing::since_start());
        let locale = settings.language.resolve();
        crate::i18n::set_locale(locale);
        let font_load = start_font_load(locale);
        let settings_done = settings.onboarding_done;
        let mut app = Self {
            worker: Worker::new(creation.egui_ctx.clone()),
            repos: Vec::new(),
            active: 0,
            settings,
            busy: None,
            notice: None,
            expanded_notice: None,
            dialog: None,
            tools: Vec::new(),
            merge_tool_exit: None,
            palette: None,
            go_to_file: None,
            show_settings: false,
            font_load,
            font_notice_shown: false,
            show_shortcuts: false,
            show_workspaces: false,
            show_profiles: false,
            profile_form: Default::default(),
            profile_delete: None,
            profile_folders: Vec::new(),
            profile_applied: None,
            workspace_rename: None,
            integrate_after_fetch: false,
            zoom_applied: false,
            git_missing: nicegit_core::runner::git_executable().is_none(),
            welcome_tip: crate::ui::tips::starting_index(),
            generation: 0,
            was_focused: true,
            activation_refresh: false,
            diff_panel_width: None,
            watcher: None,
            watched_change: None,
            watched_git_change: false,
            snapshot_task: None,
            #[cfg(test)]
            quick_loads: 0,
            #[cfg(test)]
            full_loads: 0,
            applied_appearance: None,
            theme_fade: None,
            pending_clone: None,
            pending_tag_scan: None,
            pending_cherry_review: None,
            pending_after_checkout: None,
            clone_picker: None,
            pull_request: None,
            pending_check_out: None,
            glab: nicegit_core::gitlab::GlabProgram::default(),
            recorded: Arc::new(Mutex::new(None)),
            custom_outcome: Arc::new(Mutex::new(None)),
            action_started: None,
            #[cfg(test)]
            sent_notifications: Vec::new(),
            #[cfg(test)]
            agent_launches: Vec::new(),
            preview_light: false,
            terminal: None,
            fitted_to_monitor: false,
            update_check: None,
            update_status: None,
            install: None,
            sparkle: Default::default(),
            delivery: Default::default(),
            show_whats_new: false,
            new_version_notice: false,
            installed_update: None,
            update_window: None,
            toolbar_bottom: 0.0,
            text_menu: Default::default(),
            install_failure: None,
            drafter: crate::claude::draft_with_claude,
            asker: crate::claude::ask_with_claude,
            key_file: crate::claude::key_file(),
            forge_token_file: crate::forge_tokens::token_file(),
            draft_run: None,
            draft_ready: None,
            draft_status: None,
            onboarding: crate::ui::onboarding::at_start(settings_done, initial.is_none()),
            tour_targets: Default::default(),
            sprig: Default::default(),
            #[cfg(test)]
            identity_file: None,
            #[cfg(test)]
            practice_parent: None,
            timings: crate::timing::Timings::default(),
            mission: Default::default(),
        };
        let open: Vec<PathBuf> = app.settings.open.iter().filter(|p| p.exists()).cloned().collect();
        app.active = app.settings.active.min(open.len().saturating_sub(1));
        app.repos = open.into_iter().map(Repo::new).collect();
        // The active profile's identity applies from the tabs' first reads.
        app.sync_profile_identity();
        if let Some(path) = initial.filter(|p| p.exists()) {
            app.open(path);
        } else if !app.repos.is_empty() {
            app.load_repo(app.active, true);
        }
        // A repository read during window creation shows in the first frame.
        app.receive();
        app.sync_sparkle(false);
        #[cfg(not(test))]
        if !app.uses_sparkle() {
            app.start_due_update_check();
        }
        app.initialise_highlights();
        crate::timing::report("app created", crate::timing::since_start());
        app
    }

    // MARK: Tabs

    pub fn repo(&self) -> Option<&Repo> {
        self.repos.get(self.active)
    }

    pub fn repo_mut(&mut self) -> Option<&mut Repo> {
        self.repos.get_mut(self.active)
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.repo().and_then(|r| r.snapshot.as_deref())
    }

    pub fn idle(&self) -> bool {
        self.busy.is_none() && self.snapshot().is_some()
    }

    /// Opens a repository in a new tab, or switches to its tab if already open.
    pub fn open(&mut self, path: PathBuf) {
        if self.busy.is_some() {
            return;
        }
        let path = strip_verbatim(path.canonicalize().unwrap_or(path));
        if let Some(index) = self.repos.iter().position(|r| r.path == path) {
            self.switch_to(index);
            return;
        }
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing before opening another repository."), true);
            return;
        }
        self.save_draft();
        self.cancel_questions();
        self.repos.push(Repo::new(path));
        self.active = self.repos.len() - 1;
        self.tools.clear();
        self.sync_profile_identity();
        self.load_repo(self.active, true);
    }

    /// Applies the saved interface size at launch, then remembers changes to it, whether from
    /// Settings or from Command-plus, Command-minus, and Command-0.
    fn keep_zoom(&mut self, ctx: &egui::Context) {
        if self.zoom_applied {
            let zoom = ctx.zoom_factor();
            // The panels' widths are in points, so after a change in size they are fitted to the
            // window again; otherwise a larger interface would squeeze the history and diff.
            if (zoom - self.settings.zoom).abs() > 0.001 {
                restore_panel_widths(ctx);
            }
            self.settings.zoom = zoom;
        } else {
            ctx.set_zoom_factor(self.settings.zoom.clamp(MIN_ZOOM, MAX_ZOOM));
            // The saved accessibility choices apply from the first frame.
            crate::theme::set_reduce_motion(ctx, self.settings.reduce_motion);
            self.zoom_applied = true;
        }
    }

    /// Opens folders dropped onto the window as repositories. While something is dragged over
    /// the window, it says what dropping it will do.
    fn drop_folders(&mut self, ctx: &egui::Context) {
        let (hovering, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.clone()));
        if hovering {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop target")));
            let c = crate::theme::colors(ctx.theme() == egui::Theme::Dark);
            painter.rect_filled(screen, 0.0, c.accent.gamma_multiply(0.12));
            painter.rect_stroke(screen.shrink(6.0), 12.0, egui::Stroke::new(2.0, c.accent), egui::StrokeKind::Inside);
            // On a solid label, so the words stay readable over whatever is beneath.
            let text = painter.layout_no_wrap(
                tr("Drop a folder to open it, or a patch to apply it").into(),
                egui::FontId::proportional(18.0),
                c.accent_text,
            );
            let label = egui::Rect::from_center_size(screen.center(), text.size() + egui::vec2(36.0, 22.0));
            painter.rect_filled(label, 10.0, c.accent);
            painter.galley(label.center() - text.size() / 2.0, text, c.accent_text);
        }
        let paths: Vec<PathBuf> =
            dropped.iter().map(|file| file.path().to_path_buf()).filter(|path| !path.as_os_str().is_empty()).collect();
        if paths.is_empty() {
            return;
        }
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| path.is_dir());
        // A folder that is not a repository is offered a search inside it, once; the others open.
        let (repositories, others): (Vec<PathBuf>, Vec<PathBuf>) = folders.into_iter().partition(|folder| folder.join(".git").exists());
        for folder in repositories {
            self.open(folder);
        }
        if let Some(folder) = others.into_iter().next() {
            self.dialog = Some(crate::ui::dialogs::Dialog::FindOffer { folder });
        }
        let (patches, files): (Vec<PathBuf>, Vec<PathBuf>) =
            files.into_iter().partition(|path| crate::tools::apply_patch::is_patch_file(path));
        if let Some(patch) = patches.into_iter().next() {
            self.open_dropped_patch(patch);
        }
        if !files.is_empty() {
            self.notify(tr("Drop a folder to open it as a repository, or a .patch or .diff file to apply it."), true);
        }
    }

    /// Opens a patch file dropped onto the window in the Apply patch window. It needs an open
    /// repository, since the patch applies to its checkout.
    fn open_dropped_patch(&mut self, patch: PathBuf) {
        if self.snapshot().is_none() {
            self.notify(tr("Open a repository before applying a patch."), true);
            return;
        }
        self.open_tool(Box::new(crate::tools::apply_patch::ApplyPatchWindow::new(Some(patch))));
    }

    pub fn switch_to(&mut self, index: usize) {
        if index >= self.repos.len() || self.busy.is_some() {
            return;
        }
        if index == self.active {
            if self.repos[index].snapshot.is_none() && !self.repos[index].loading {
                self.load_repo(index, true);
            }
            return;
        }
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing before switching repositories."), true);
            return;
        }
        self.save_draft();
        self.cancel_questions();
        self.timings.switch = Some((index, Instant::now()));
        self.active = index;
        self.tools.clear();
        let repo = &self.repos[index];
        if repo.snapshot.is_none() || repo.last_load.elapsed() > Duration::from_secs(2) {
            self.load_repo(index, true);
        } else {
            // A tab read moments ago in the background shows as it is, and counts as opened now.
            let path = repo.path.clone();
            self.settings.remember(path);
            self.watch_active();
        }
    }

    pub fn close_tab(&mut self, index: usize) {
        if index >= self.repos.len() || self.busy.is_some() {
            return;
        }
        if index == self.active {
            if self.has_unsaved_editor() {
                self.notify(tr("Save or close the file you are editing first."), true);
                return;
            }
            self.save_draft();
            self.tools.clear();
        }
        self.repos.remove(index);
        if self.active >= self.repos.len() {
            self.active = self.repos.len().saturating_sub(1);
        } else if index < self.active {
            self.active -= 1;
        }
        if self.repos.get(self.active).is_some_and(|r| r.snapshot.is_none()) {
            self.load_repo(self.active, true);
        }
    }

    /// Closes every repository tab but `keep`, which becomes the active one. Refused while an
    /// action runs or the editor has unsaved text, as closing a single tab is.
    pub fn close_other_tabs(&mut self, keep: usize) {
        if keep >= self.repos.len() || self.busy.is_some() {
            return;
        }
        // Checked before switching, so the refusal names closing rather than switching.
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing first."), true);
            return;
        }
        if keep != self.active {
            self.switch_to(keep);
            if keep != self.active {
                return;
            }
        }
        self.save_draft();
        let kept = self.repos.remove(self.active);
        self.repos.clear();
        self.repos.push(kept);
        self.active = 0;
        self.watch_active();
    }

    pub fn choose_folder(&mut self) {
        if self.busy.is_some() {
            return;
        }
        if let Some(folder) = crate::file_dialog::pick_folder(tr("Open a Git repository")) {
            self.open(folder);
        }
    }

    // MARK: Loading

    pub fn load(&mut self, deliberate: bool) {
        self.load_repo(self.active, deliberate);
    }

    /// The full ref names of the branches the active repository's commit graph leaves out.
    pub fn hidden_branches(&self) -> Vec<String> {
        self.repos.get(self.active).map(|repo| self.settings.hidden_branches_of(&repo.path)).unwrap_or_default()
    }

    /// Hides a branch from the active repository's commit graph, or shows it again, then reloads
    /// the history. Like a scope change, the reload is deliberate, so the graph updates at once.
    pub fn set_branch_hidden(&mut self, branch: &Branch, hidden: bool) {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        let folder = repo.path.clone();
        let reference = branch.full_ref();
        self.settings.change_hidden_branches(&folder, |set| {
            if hidden {
                set.insert(reference);
            } else {
                set.remove(&reference);
            }
        });
        self.load(true);
    }

    /// The full ref name of the branch the active repository's commit graph shows alone, if any.
    pub fn solo_branch(&self) -> Option<String> {
        self.repos.get(self.active).and_then(|repo| self.settings.solo_branch_of(&repo.path))
    }

    /// Shows only `reference`'s branch in the active repository's commit graph, or, with `None`,
    /// shows the whole graph again. Then reloads the history, as hiding a branch does.
    pub fn set_solo_branch(&mut self, reference: Option<String>) {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        let folder = repo.path.clone();
        self.settings.set_solo_branch(&folder, reference);
        self.load(true);
    }

    /// Shows every branch hidden from the active repository's commit graph, then reloads the history.
    pub fn show_all_branches(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        let folder = repo.path.clone();
        self.settings.change_hidden_branches(&folder, BTreeSet::clear);
        self.load(true);
    }

    /// Narrows the active repository's commit history by `filter`, then reloads it, as a scope
    /// change does. Nothing changes while another action runs, or when `filter` is already shown.
    pub fn set_history_filter(&mut self, filter: nicegit_core::HistoryFilter) {
        if self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        repo.filter_draft = None;
        if repo.history_filter == filter {
            return;
        }
        repo.history_filter = filter;
        self.load(true);
    }

    pub(crate) fn load_repo(&mut self, index: usize, deliberate: bool) {
        self.start_load(index, deliberate, false);
    }

    /// Refreshes only the working-tree status of the active repository, keeping the rest of its
    /// snapshot. It is for a watched file change that touched nothing in the Git directory.
    fn load_quick(&mut self) {
        self.start_load(self.active, false, true);
    }

    /// Starts a load of one repository: a full load, or a quick status refresh when `quick` and a
    /// snapshot exists to refresh. Both share the generation and loading bookkeeping. A quick
    /// refresh never writes the index, so it is never deliberate.
    fn start_load(&mut self, index: usize, deliberate: bool, quick: bool) {
        if self.busy.is_some() {
            return;
        }
        // Nothing runs Git in a repository before its own settings are checked for programs, and
        // trusted with the person's answer if they name any (see `trust`).
        if self.repos.get(index).is_some_and(|repo| !crate::trust::is_cleared(&repo.path)) {
            self.request_trust_check(index, deliberate);
            return;
        }
        let Some(repo) = self.repos.get_mut(index) else { return };
        self.generation += 1;
        repo.generation = self.generation;
        repo.loading = true;
        repo.last_load = Instant::now();
        // A deliberate load reads the pull request status again, once the snapshot arrives.
        if deliberate {
            repo.pr_checked_at = None;
            repo.open_requests_at = None;
        }
        let limit = repo.history_limit;
        let scope = nicegit_core::HistoryScope::from(self.settings.history_scope);
        let hidden = self.settings.hidden_branches_of(&repo.path);
        let solo = self.settings.solo_branch_of(&repo.path);
        let filter = repo.history_filter.clone();
        let path = repo.path.clone();
        // The tools are read on deliberate loads and on the first load, not on every watched change,
        // so an automatic refresh does not start another Git process.
        if deliberate || repo.external_tools.is_none() {
            let previous = repo.external_tools.take().and_then(|mut task| task.get().cloned());
            let tools_path = path.clone();
            let context = self.worker.context.clone();
            repo.external_tools =
                Some(Task::spawn_with(&context, previous, move || GitClient::new().configured_tools(&tools_path).unwrap_or_default()));
        }
        let previous = if quick { repo.snapshot.as_deref().cloned() } else { None };
        // The root a previous snapshot reported saves asking Git for it again.
        let root = repo.snapshot.as_ref().map(|snapshot| PathBuf::from(&snapshot.root_path));
        // Any load of the active repository started now reads the checkout as it is, so changes
        // noticed before it are covered. A background read of another tab covers nothing watched.
        if index == self.active {
            self.watched_git_change = false;
        }
        match previous {
            Some(previous) => {
                #[cfg(test)]
                {
                    self.quick_loads += 1;
                }
                self.worker.quick_load(self.generation, path, previous, limit, scope, hidden, solo, filter);
            }
            None => {
                #[cfg(test)]
                {
                    self.full_loads += 1;
                }
                let key = crate::preload::Key {
                    path: path.clone(),
                    limit,
                    scope: self.settings.history_scope,
                    hidden: hidden.clone(),
                    solo: solo.clone(),
                    identity: self.active_profile().and_then(crate::settings::Profile::identity).map(|i| (i.name, i.email, i.signing_key)),
                };
                let preloaded =
                    if deliberate && filter == nicegit_core::HistoryFilter::default() { crate::preload::take(&key) } else { None };
                match preloaded {
                    Some(result) => self.worker.load_preloaded(self.generation, path, result),
                    None => self.worker.load(self.generation, path, root, deliberate, limit, scope, hidden, solo, filter),
                }
            }
        }
        if deliberate || self.repos[index].identity.is_none() {
            self.start_identity_read(index);
        }
    }

    /// Starts checking a repository's own settings for programs, in the background. The load waits
    /// for the check, and for the person's answer when there are programs to trust.
    fn request_trust_check(&mut self, index: usize, deliberate: bool) {
        let context = self.worker.context.clone();
        let Some(repo) = self.repos.get_mut(index) else { return };
        if repo.awaiting_trust() {
            return;
        }
        repo.trust_deliberate = deliberate;
        let path = repo.path.clone();
        repo.trust_task = Some(Task::spawn(&context, move || GitClient::new().risky_local_settings(&path)));
    }

    /// Takes each finished settings check. A repository with no programs in its settings, or with
    /// settings the person already trusted, is read at once; any other waits for the prompt.
    fn receive_trust_checks(&mut self) {
        for index in 0..self.repos.len() {
            let Some(task) = self.repos[index].trust_task.as_mut() else { continue };
            let Some(result) = task.get().cloned() else { continue };
            let repo = &mut self.repos[index];
            repo.trust_task = None;
            let deliberate = repo.trust_deliberate;
            match result {
                Err(error) => repo.error = Some(error.to_string()),
                Ok(settings) => {
                    let trusted = settings.is_empty()
                        || self.settings.trusted_repositories.get(&crate::trust::settings_key(&repo.path))
                            == Some(&nicegit_core::repo_trust::fingerprint(&settings));
                    if trusted {
                        crate::trust::mark_cleared(&repo.path);
                        self.start_load(index, deliberate, false);
                    } else {
                        repo.trust_risky = Some(settings);
                    }
                }
            }
        }
        // One prompt at a time, and none while an action runs.
        if self.dialog.is_none() && self.busy.is_none() {
            if let Some(repo) = self.repos.iter().find(|repo| repo.trust_risky.is_some()) {
                self.dialog = Some(crate::ui::dialogs::Dialog::TrustRepository {
                    path: repo.path.clone(),
                    settings: repo.trust_risky.clone().unwrap_or_default(),
                });
            }
        }
    }

    /// Applies the person's answer in the trust prompt. Trusting saves these settings for the
    /// repository and loads it; declining closes its tab and leaves Recent as it was.
    pub(crate) fn answer_trust(&mut self, path: PathBuf, settings: Vec<nicegit_core::repo_trust::RiskySetting>, trust: bool) {
        let Some(index) = self.repos.iter().position(|repo| repo.path == path) else { return };
        if trust {
            self.settings.trusted_repositories.insert(crate::trust::settings_key(&path), nicegit_core::repo_trust::fingerprint(&settings));
            crate::trust::mark_cleared(&path);
            let deliberate = self.repos[index].trust_deliberate;
            self.repos[index].trust_risky = None;
            self.start_load(index, deliberate, false);
        } else {
            self.repos[index].trust_risky = None;
            self.close_tab(index);
        }
    }

    /// Reads the other open tabs in the background once the active one is shown, a couple at a
    /// time, so switching to any of them shows it at once. These reads never write the index, and
    /// each tab refreshes again when it is switched to, as before.
    fn read_other_tabs(&mut self) {
        const AT_ONCE: usize = 2;
        if self.busy.is_some() || !self.repo().is_some_and(|repo| repo.snapshot.is_some() && !repo.loading) {
            return;
        }
        let reading = self.repos.iter().enumerate().filter(|(index, repo)| *index != self.active && repo.loading).count();
        let waiting: Vec<usize> = self
            .repos
            .iter()
            .enumerate()
            .filter(|(index, repo)| {
                *index != self.active && repo.snapshot.is_none() && !repo.loading && repo.error.is_none() && !repo.awaiting_trust()
            })
            .map(|(index, _)| index)
            .take(AT_ONCE.saturating_sub(reading))
            .collect();
        for index in waiting {
            self.start_load(index, false, false);
        }
    }

    /// Fetches the open repository from its remotes every few minutes, as Settings chooses, so
    /// ahead and behind counts stay current. It waits while anything else runs, a dialog is
    /// open, or the editor holds unsaved text, and a failure shows quietly in the status bar.
    fn auto_fetch(&mut self, ctx: &egui::Context) {
        let minutes = self.settings.auto_fetch_minutes;
        let Some(repo) = self.repos.get(self.active) else { return };
        if minutes == 0 || repo.snapshot.as_ref().is_none_or(|s| s.remotes.is_empty()) {
            return;
        }
        let now = Instant::now();
        if now < repo.next_fetch {
            ctx.request_repaint_after(repo.next_fetch - now);
            return;
        }
        let quiet = self.busy.is_none()
            && self.dialog.is_none()
            && self.palette.is_none()
            && self.go_to_file.is_none()
            && !repo.loading
            && !self.has_unsaved_editor()
            && !self.tools.iter().any(|tool| tool.holds_refresh());
        if !quiet {
            ctx.request_repaint_after(Duration::from_secs(5));
            return;
        }
        self.repos[self.active].next_fetch = now + Duration::from_secs(u64::from(minutes) * 60);
        self.act(BACKGROUND_FETCH, |client, path| client.fetch(path).map(|_| None));
    }

    /// Reads the active checkout's pull request status every few minutes while the window is
    /// focused. It is lighter than auto-fetch: only `gh` runs, and nothing waits on Git. It waits
    /// while an action runs, a dialog is open, or the repository is loading.
    fn auto_pr_status(&mut self, ctx: &egui::Context) {
        if !self.was_focused {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        if repo.snapshot.is_none() {
            return;
        }
        let now = Instant::now();
        if let Some(checked) = repo.pr_checked_at {
            let due = checked + PR_STATUS_INTERVAL;
            if now < due {
                ctx.request_repaint_after(due - now);
                return;
            }
        }
        let quiet = self.busy.is_none() && self.dialog.is_none() && !repo.loading;
        if !quiet {
            ctx.request_repaint_after(Duration::from_secs(5));
            return;
        }
        let active = self.active;
        self.refresh_pr_status(active);
        ctx.request_repaint_after(PR_STATUS_INTERVAL);
    }

    /// Takes a snapshot of the active repository in the background, now, rather than when the timer
    /// is due. Nothing is started while another snapshot is being taken.
    pub fn start_snapshot(&mut self, ctx: &egui::Context) {
        if self.snapshot_task.is_some() {
            return;
        }
        let keep_days = u64::from(self.settings.snapshot_keep_days.max(1));
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        let path = repo.path.clone();
        repo.snapshot_changed_at = None;
        repo.snapshot_saved_at = Some(Instant::now());
        self.snapshot_task = Some(Task::spawn(ctx, move || {
            autosnapshot::save_and_prune(&GitClient::new(), &path, keep_days);
        }));
    }

    /// Saves the active repository's files every few minutes while they change, as Settings chooses.
    /// A change is saved once the files have settled, and never sooner than the interval after the
    /// last save. It waits while an action, a dialog, a load, or unsaved editor text is in the way,
    /// and while the checkout is in the middle of a Git operation.
    fn auto_snapshot(&mut self, ctx: &egui::Context) {
        if let Some(task) = self.snapshot_task.as_mut() {
            if task.get().is_none() {
                return;
            }
            self.snapshot_task = None;
        }
        if !self.settings.snapshots_enabled {
            return;
        }
        let interval = Duration::from_secs(u64::from(self.settings.snapshot_interval_minutes.max(1)) * 60);
        let Some(repo) = self.repos.get(self.active) else { return };
        let Some(changed) = repo.snapshot_changed_at else { return };
        let now = Instant::now();
        let due = repo.snapshot_saved_at.map_or(now, |saved| saved + interval).max(changed + SETTLE);
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        let ready = repo.snapshot.as_ref().is_some_and(|snapshot| snapshot.operation.is_none()) && self.snapshot_keep_days().is_some();
        let quiet = self.busy.is_none() && self.dialog.is_none() && self.palette.is_none() && !repo.loading && !self.has_unsaved_editor();
        if !quiet || !ready {
            ctx.request_repaint_after(RETRY);
            return;
        }
        self.start_snapshot(ctx);
    }

    /// How many days snapshots are kept, when the active repository is saved in snapshots: Settings
    /// has them on, and the repository has working files whose state has been read.
    pub fn snapshot_keep_days(&self) -> Option<u64> {
        let repo = self.repo()?;
        let has_files = repo.shape.is_some_and(|shape| !shape.bare);
        (self.settings.snapshots_enabled && has_files).then(|| u64::from(self.settings.snapshot_keep_days.max(1)))
    }

    /// The snapshot settings for a save before an action that rewrites working files, or `None`
    /// when the shown working tree is clean: then every file is already in HEAD, and the save
    /// would only cost a full scan before the action.
    fn rewrite_keep_days(&self) -> Option<u64> {
        let dirty = self.repo().and_then(|repo| repo.snapshot.as_ref()).is_none_or(|snapshot| !snapshot.status.is_empty());
        self.snapshot_keep_days().filter(|_| dirty)
    }

    /// Wraps an action that can overwrite or remove working files, so the files are saved as a
    /// snapshot first. Use it at each place that starts such an action, as `act` takes no snapshot.
    pub fn guard_rewrite<R>(
        &self,
        action: impl FnOnce(&GitClient, &Path) -> R + Send + 'static,
    ) -> impl FnOnce(&GitClient, &Path) -> R + Send + 'static {
        autosnapshot::before_rewrite(self.rewrite_keep_days(), action)
    }

    /// Runs an action that changes the repository in the background, then refreshes it.
    /// Refused while another action runs or the editor has unsaved text.
    pub fn act(&mut self, label: &str, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        self.start_action(label, false, action);
    }

    /// Only for staging actions that leave refs and the working files alone.
    pub fn act_index(&mut self, label: &str, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        self.start_action(label, true, action);
    }

    fn start_action(&mut self, label: &str, index_only: bool, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        if self.busy.is_some() {
            return;
        }
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing before changing the repository."), true);
            return;
        }
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        // Do not supersede an in-flight history load or a pending ref change
        // with a status-only read. The worker also checks the actual checkout.
        let previous = if index_only && !repo.loading && !self.watched_git_change { repo.snapshot.clone() } else { None };
        self.generation += 1;
        repo.generation = self.generation;
        repo.loading = true;
        repo.last_load = Instant::now();
        // The refresh covers all changes already observed before dispatch.
        self.watched_change = None;
        self.watched_git_change = false;
        self.busy = Some(label.to_string());
        self.timings.action = Some((label.to_string(), Instant::now()));
        self.action_started = Some(Instant::now());
        // A background fetch leaves the last message for the person to read.
        if label != BACKGROUND_FETCH {
            self.notice = None;
        }
        let limit = repo.history_limit;
        let scope = nicegit_core::HistoryScope::from(self.settings.history_scope);
        let hidden = self.settings.hidden_branches_of(&repo.path);
        let solo = self.settings.solo_branch_of(&repo.path);
        let filter = repo.history_filter.clone();
        let root = repo.snapshot.as_ref().map(|snapshot| PathBuf::from(&snapshot.root_path));
        self.worker.act(self.generation, repo.path.clone(), root, previous, label.to_string(), limit, scope, hidden, solo, filter, action);
    }

    /// Runs an action that moves the current branch, recording it so it can be undone. Only a
    /// completed move is recorded: an operation that stopped partway is not undoable.
    pub fn act_recording(&mut self, label: &str, title: &str, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        self.act_recording_detail(label, title, None, action);
    }

    /// Like `act_recording`, with the detail Undo and Redo name the step by, such as the commit's summary.
    pub fn act_recording_detail(
        &mut self,
        label: &str,
        title: &str,
        detail: Option<String>,
        action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static,
    ) {
        let mode = match title {
            "Commit" | "Amend" | "Undo commit" => UndoMode::Soft,
            _ => UndoMode::Keep,
        };
        self.act_recording_mode_detail(label, title, detail, mode, action);
    }

    pub fn act_recording_mode_detail(
        &mut self,
        label: &str,
        title: &str,
        detail: Option<String>,
        mode: UndoMode,
        action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static,
    ) {
        let Some(snapshot) = self.snapshot() else { return };
        let (branch, before) = (snapshot.current_branch.clone(), snapshot.head_hash.clone());
        let on_branch = snapshot.is_on_branch();
        let title = title.to_string();
        let slot = self.recorded.clone();
        self.act(label, move |client, path| {
            let result = action(client, path)?;
            if let (true, Some(before)) = (on_branch, before) {
                let state = client.checkout_state(path)?;
                if state.operation.is_none() && state.current_branch == branch {
                    if let Some(after) = state.head_hash.filter(|after| *after != before) {
                        let step = UndoStep::BranchMove { branch, before, after, mode };
                        *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Recorded::Step(HistoryEntry { title, detail, step }));
                    }
                }
            }
            Ok(result)
        });
    }

    /// Runs a squash merge. HEAD does not move, so nothing is recorded for Undo. Once it succeeds,
    /// an empty commit box is filled with a summary for the squashed commit.
    pub fn act_squash(&mut self, source_name: String, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        let slot = self.recorded.clone();
        let summary = format!("Squash merge of {source_name}");
        self.act(tr("Squash"), move |client, path| {
            let result = action(client, path)?;
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Recorded::SquashSummary(summary));
            Ok(result)
        });
    }

    /// Runs an action that returns its own undo record, such as deleting a branch.
    pub fn act_with_record(
        &mut self,
        label: &str,
        action: impl FnOnce(&GitClient, &Path) -> nicegit_core::Result<(Option<String>, Option<Recorded>)> + Send + 'static,
    ) {
        let slot = self.recorded.clone();
        self.act(label, move |client, path| {
            let (message, record) = action(client, path)?;
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = record;
            Ok(message)
        });
    }

    /// Like `act_with_record`, for an action whose record is kept even when the action fails after
    /// some of its work succeeded, such as deleting several branches that stopped partway.
    pub fn act_with_outcome_record(
        &mut self,
        label: &str,
        action: impl FnOnce(&GitClient, &Path) -> (ActionResult, Option<Recorded>) + Send + 'static,
    ) {
        let slot = self.recorded.clone();
        self.act(label, move |client, path| {
            let (result, record) = action(client, path);
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = record;
            result
        });
    }

    /// Removes the empty `gpg.format` Git rejects whenever it signs or checks a signature, from the
    /// file Git named, then loads the active repository again.
    pub fn remove_empty_gpg_format(&mut self, file: String) {
        if self.busy.is_some() {
            return;
        }
        let directory = self.repo().map(|repo| repo.path.clone()).unwrap_or_else(std::env::temp_dir);
        match nicegit_core::GitClient::new().remove_empty_gpg_format(&file, &directory) {
            Ok(()) => {
                self.notify(tr_fmt!("Removed the empty gpg.format setting from {file}.", file = file), false);
                if let Some(repo) = self.repos.get_mut(self.active) {
                    repo.error = None;
                }
                self.load(true);
            }
            Err(error) => {
                let text = tr("Could not remove the gpg.format setting.").to_string();
                if let Some(repo) = self.repos.get_mut(self.active).filter(|repo| repo.snapshot.is_none()) {
                    repo.error = Some(format!("{text}\n{error}"));
                }
                self.notice = Some(Notice { text, is_error: true, action: None, detail: Some(error.to_string()) });
            }
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, is_error: bool) {
        self.notice = Some(Notice { text: text.into(), is_error, action: None, detail: None });
    }

    /// Shows a desktop notification for finished work, when the window is in the background and
    /// the setting is on. Tests record the notification instead.
    fn notify_finished(&mut self, event: FinishedWork) {
        let Some((title, body)) = crate::notifications::notification_for(&event, self.was_focused, self.settings.notify_when_finished)
        else {
            return;
        };
        #[cfg(test)]
        self.sent_notifications.push((title, body));
        #[cfg(not(test))]
        crate::notifications::send(title, body);
    }

    /// The commits a background fetch brought onto the current branch's upstream: how much further
    /// behind the branch is than the snapshot before the fetch showed. None when the branch or
    /// its upstream changed, or either count is unknown.
    fn upstream_commits_gained(&self, index: usize, fresh: &Snapshot) -> Option<FinishedWork> {
        let previous = self.repos[index].snapshot.as_deref()?;
        if previous.current_branch != fresh.current_branch || previous.upstream != fresh.upstream {
            return None;
        }
        let (before, after) = (previous.behind?, fresh.behind?);
        Some(FinishedWork::NewUpstreamCommits {
            repo: self.repos[index].name(),
            upstream: fresh.upstream.clone()?,
            count: after.saturating_sub(before),
        })
    }

    fn receive(&mut self) {
        while let Ok(message) = self.worker.receiver.try_recv() {
            match message {
                Message::Loaded { generation, path, action, snapshot } => {
                    let started = if action.is_some() { self.action_started.take() } else { None };
                    if action.is_some() {
                        self.busy = None;
                        self.timings.action_done();
                    }
                    let Some(index) = self.repos.iter().position(|r| r.path == path && r.generation == generation) else { continue };
                    self.repos[index].loading = false;
                    let mut action_failed = false;
                    let history_note = if action.is_some() { self.take_record(index) } else { None };
                    // A custom action reports its own outcome, which the action itself could not carry back.
                    if action.is_some() {
                        if let Some(outcome) = self.take_custom_outcome() {
                            action_failed = self.report_custom_outcome(outcome);
                        }
                    }
                    if let Some((label, result)) = &action {
                        // Fetching, by hand, in the background, or as part of Pull, resets the timer. A fetch of one
                        // remote leaves the others unfetched, so it does not.
                        if matches!(label.as_str(), BACKGROUND_FETCH | "Fetch" | "Pull") {
                            let repo = &mut self.repos[index];
                            let minutes = u64::from(self.settings.auto_fetch_minutes.max(1));
                            repo.next_fetch = Instant::now() + Duration::from_secs(minutes * 60);
                            match result {
                                Ok(_) => {
                                    repo.last_fetched = Some(Instant::now());
                                    repo.fetch_problem = None;
                                }
                                Err(error) if label == BACKGROUND_FETCH => repo.fetch_problem = Some(error.to_string()),
                                Err(_) => {}
                            }
                        }
                    }
                    // Pushing, pulling, and fetching can change the pull request or its checks, so it is read again.
                    let changes_pull_request =
                        matches!(&action, Some((label, _)) if crate::ui::pull_request::CHANGES_PULL_REQUEST.contains(&label.as_str()));
                    let remote_fetch = matches!(&action, Some((label, _)) if label.starts_with(REMOTE_FETCH_PREFIX));
                    if changes_pull_request || remote_fetch {
                        self.repos[index].pr_checked_at = None;
                        self.repos[index].open_requests_at = None;
                    }
                    let fetched = matches!(&action, Some((label, Ok(_))) if label == "Fetch");
                    let fetch_failed = matches!(&action, Some((label, Err(_))) if label == "Fetch");
                    let background_fetched = matches!(&action, Some((label, Ok(_))) if label == BACKGROUND_FETCH);
                    // An action the person started is announced once it is known how it ended, when NiceGit is in the background.
                    if let (Some((label, result)), Some(started)) = (&action, started) {
                        if label != BACKGROUND_FETCH {
                            let event = FinishedWork::Action {
                                label: label.clone(),
                                repo: self.repos[index].name(),
                                elapsed: started.elapsed(),
                                error: result.as_ref().err().map(|error| error.to_string()),
                            };
                            self.notify_finished(event);
                        }
                    }
                    // An action that changes the commit identity is followed by a fresh read of it.
                    let identity_changed =
                        matches!(&action, Some((label, _)) if crate::tools::repository_settings::changes_identity(label));
                    let action = action.filter(|(label, _)| label != BACKGROUND_FETCH);
                    // A commit that failed gives its message back; one that was made keeps it cleared,
                    // and the box starts from the commit template for the next one.
                    let mut made_commit = false;
                    let mut sent_sign: Option<bool> = None;
                    if let Some((label, result)) = &action {
                        if matches!(label.as_str(), "Commit" | "Amend" | "Commit and push") {
                            let repo = &mut self.repos[index];
                            let sent = repo.sent_draft.take();
                            sent_sign = repo.sent_sign.take();
                            let committed = match result {
                                Ok(_) => true,
                                Err(error) => label == "Commit and push" && error.to_string().contains("The commit was made"),
                            };
                            if let (false, Some(sent)) = (committed, sent) {
                                if repo.draft.is_empty() {
                                    repo.draft = sent;
                                }
                            }
                            made_commit = committed;
                        }
                    }
                    if made_commit {
                        self.start_template_read(index);
                    }
                    // Git's own error, when an action failed in a way the refresh may explain better.
                    let mut stopped_with: Option<String> = None;
                    if let Some((label, result)) = action {
                        match result {
                            Ok(Some(text)) => self.record_result(index, &text),
                            Ok(None) => {}
                            // A hook refused the commit, so nothing was made. The notice offers the same commit
                            // again with hooks skipped, for the checkout the commit was made on.
                            Err(GitError::HookRejected { output, .. })
                                if matches!(label.as_str(), "Commit" | "Amend" | "Commit and push") =>
                            {
                                action_failed = true;
                                let kind = match label.as_str() {
                                    "Amend" => HookCommit::Amend,
                                    "Commit and push" => HookCommit::CommitAndPush,
                                    _ => HookCommit::Commit,
                                };
                                let retry = self.repos[index].snapshot.as_ref().map(|s| HookRetry {
                                    kind,
                                    branch: s.current_branch.clone(),
                                    head: s.head_hash.clone(),
                                    sign: sent_sign,
                                });
                                self.notice = Some(Notice {
                                    text: tr("A Git hook stopped the commit.").into(),
                                    is_error: true,
                                    action: retry.map(NoticeAction::CommitWithoutHooks),
                                    detail: Some(output),
                                });
                            }
                            // Git could not sign the commit, so nothing was made. The notice names the
                            // signing setup and the commit box's Sign toggle, with Git's explanation below.
                            Err(GitError::SigningRejected { output, .. })
                                if matches!(label.as_str(), "Commit" | "Amend" | "Commit and push") =>
                            {
                                action_failed = true;
                                self.notice = Some(Notice {
                                    text: nicegit_core::models::COMMIT_NOT_SIGNED.into(),
                                    is_error: true,
                                    action: None,
                                    detail: Some(output),
                                });
                            }
                            // The tag was created before its push failed, so the notice must say so
                            // rather than be mapped to a generic remote explanation.
                            Err(error) if label == "Create tag" && error.to_string().contains("but could not push it to") => {
                                action_failed = true;
                                let text = match &error {
                                    GitError::CommandFailed { message, .. } => message.clone(),
                                    other => other.to_string(),
                                };
                                self.notice = Some(Notice { text, is_error: true, action: None, detail: Some(error.to_string()) });
                            }
                            // A bulk resolution that resolved no file reports the files it could not, as its
                            // whole notice rather than as a failed command.
                            Err(error) if label == "Resolve conflicts" => {
                                action_failed = true;
                                let text = match &error {
                                    GitError::CommandFailed { message, .. } => message.clone(),
                                    other => other.to_string(),
                                };
                                self.notice = Some(Notice { text, is_error: true, action: None, detail: Some(error.to_string()) });
                            }
                            Err(error) if label == "Force push" && lease_was_refused(&error.to_string()) => {
                                action_failed = true;
                                self.notice = Some(Notice {
                                    text: tr("The remote branch changed since you last fetched, so nothing was pushed. Fetch, review, and try again.").into(),
                                    is_error: true,
                                    action: None,
                                    detail: Some(error.to_string()),
                                });
                            }
                            Err(error) if matches!(label.as_str(), "Push" | "Commit and push") && push_needs_pull(&error.to_string()) => {
                                action_failed = true;
                                // The snapshot is still the one from before the push, so its counts show whether the
                                // branch had commits of its own as well as the remote's.
                                let diverged = self.repos[index].snapshot.as_ref().is_some_and(|s| s.ahead > Some(0) && s.behind > Some(0));
                                let text = match (label.as_str(), diverged) {
                                    ("Commit and push", _) => tr(
                                        "Your commit was made, but the push was refused because the remote has commits this branch does not. Merge them or rebase onto them, then push again.",
                                    ),
                                    ("Push", true) => tr(
                                        "The push was refused because the remote has commits this branch does not. Merge them or rebase onto them, then push again. If you rewrote commits that were already pushed, use Force push… instead.",
                                    ),
                                    _ => tr(
                                        "The push was refused because the remote has commits this branch does not. Merge them or rebase onto them, then push again.",
                                    ),
                                };
                                self.notice = Some(Notice {
                                    text: text.into(),
                                    is_error: true,
                                    action: Some(NoticeAction::Integrate),
                                    detail: Some(error.to_string()),
                                });
                            }
                            // Pull only fast-forwards, so a branch that has diverged from its upstream is
                            // refused. The notice offers the same merge or rebase choice as a refused push.
                            Err(error) if label == "Pull" && pull_needs_integration(&error.to_string()) => {
                                action_failed = true;
                                // The snapshot is the one from before the pull, so its upstream is still the displayed one.
                                let upstream = self.repos[index].snapshot.as_ref().and_then(|s| s.upstream.clone());
                                let upstream = upstream.unwrap_or_else(|| tr("its upstream").into());
                                self.notice = Some(Notice {
                                    text: tr_fmt!(
                                        "Your branch and {upstream} have both changed, so Pull cannot simply move your branch forward. Merge {upstream}'s commits or rebase onto them.",
                                        upstream = upstream
                                    ),
                                    is_error: true,
                                    action: Some(NoticeAction::Integrate),
                                    detail: Some(error.to_string()),
                                });
                            }
                            Err(error) if label == "Continue" && blocked_by_unstaged_changes(&error.to_string()) => {
                                action_failed = true;
                                self.notice = Some(Notice {
                                    text: tr("Stage or discard your unstaged changes before continuing.").into(),
                                    is_error: true,
                                    action: None,
                                    detail: Some(error.to_string()),
                                });
                            }
                            // Git's own apply or pop refused over local changes to a stash. The notice offers to
                            // apply the stash on top of them, when the stash is still listed under its label.
                            Err(error) if stash_replay_label(&label).is_some() && blocked_by_local_changes(&error.to_string()) => {
                                action_failed = true;
                                let (reference, drop_after) = stash_replay_label(&label).unwrap_or_default();
                                let files = overwritten_files(&error.to_string());
                                let stash = self
                                    .snapshot()
                                    .and_then(|snapshot| snapshot.stashes.iter().find(|s| s.reference == reference))
                                    .cloned();
                                let (text, action) = match stash {
                                    Some(stash) => (
                                        tr_fmt!(
                                            "Git would overwrite your changes to {files}. NiceGit can apply the stash on top of them instead.",
                                            files = files
                                        ),
                                        Some(NoticeAction::ApplyIntoChanges { stash, drop_after }),
                                    ),
                                    None => (
                                        tr_fmt!(
                                            "Git would overwrite your changes to {files}. Commit or stash them, then try again.",
                                            files = files
                                        ),
                                        None,
                                    ),
                                };
                                self.notice = Some(Notice { text, is_error: true, action, detail: Some(error.to_string()) });
                            }
                            Err(error) if blocked_by_local_changes(&error.to_string()) => {
                                action_failed = true;
                                self.notice = Some(Notice {
                                    text: tr_fmt!(
                                        "{label} would overwrite uncommitted changes to the same files, so Git stopped. Stash or commit them, then try again.",
                                        label = label
                                    ),
                                    is_error: true,
                                    action: Some(NoticeAction::Stash),
                                    detail: Some(error.to_string()),
                                });
                            }
                            Err(error) if needs_identity(&error.to_string()) => {
                                action_failed = true;
                                self.notice = Some(Notice {
                                    text: tr("Git needs your name and email before it can commit. Set them in Repository Settings, for this repository or as a profile.").into(),
                                    is_error: true,
                                    action: Some(NoticeAction::SetIdentity),
                                    detail: Some(error.to_string()),
                                });
                            }
                            Err(error) if remote_problem(&error.to_string()).or(naming_problem(&error.to_string())).is_some() => {
                                action_failed = true;
                                let plain = remote_problem(&error.to_string()).or(naming_problem(&error.to_string())).unwrap_or_default();
                                self.notice = Some(Notice {
                                    text: format!("{label} failed. {plain}"),
                                    is_error: true,
                                    action: None,
                                    detail: Some(error.to_string()),
                                });
                            }
                            Err(error) => {
                                action_failed = true;
                                self.notify(format!("{label} failed: {error}"), true);
                                stopped_with = Some(error.to_string());
                            }
                        }
                    }
                    // Only the fetch started for a refused push offers the choice; a failed one ends it.
                    let offer_integration = fetched && std::mem::take(&mut self.integrate_after_fetch);
                    if fetch_failed {
                        self.integrate_after_fetch = false;
                    }
                    match *snapshot {
                        Ok(snapshot) => {
                            if background_fetched {
                                if let Some(event) = self.upstream_commits_gained(index, &snapshot) {
                                    self.notify_finished(event);
                                }
                            }
                            // An action that stopped at conflicts left an operation to finish: that
                            // is a pause for the person, not a failure, so it is described as one.
                            if let (Some(detail), Some(operation)) = (stopped_with.take(), snapshot.operation) {
                                let conflicts = snapshot.status.iter().filter(|e| e.kind == nicegit_core::StatusKind::Conflicted).count();
                                if conflicts > 0 {
                                    let files = tr_count("1 file", "{count} files", conflicts);
                                    // Files Git resolved from a recorded resolution still need checking.
                                    let reused = snapshot.reused_resolutions.len();
                                    let reused_note = match reused {
                                        0 => String::new(),
                                        1 => format!(" {}", tr("Git reused 1 recorded resolution. Check it before continuing.")),
                                        count => format!(
                                            " {}",
                                            tr_fmt!(
                                                "Git reused {count} recorded resolutions. Check them before continuing.",
                                                count = count
                                            )
                                        ),
                                    };
                                    self.notice = Some(Notice {
                                        text: format!(
                                            "{}{reused_note}",
                                            tr_fmt!(
                                                "The {operation} stopped at conflicts in {files}. Resolve them from the banner above the history, then continue, or abort to go back.",
                                                operation = operation.name(),
                                                files = files
                                            )
                                        ),
                                        is_error: true,
                                        action: None,
                                        detail: Some(detail),
                                    });
                                }
                            }
                            self.apply(index, snapshot);
                            if identity_changed {
                                self.start_identity_read(index);
                            }
                            // After fetching for a refused push, the upstream's commits are offered
                            // through the usual merge or rebase choice, with its preview.
                            if offer_integration && !action_failed && index == self.active {
                                if let Some(upstream) = self.upstream_branch() {
                                    self.dialog = Some(crate::ui::dialogs::Dialog::Integrate { source: upstream });
                                }
                            }
                        }
                        Err(error) => {
                            if self.repos[index].snapshot.is_none() {
                                self.repos[index].error = Some(error.to_string());
                            } else if !action_failed {
                                // The action itself completed; only the refresh failed.
                                let done = self.notice.take().map(|n| n.text + " ").unwrap_or_default();
                                self.notify(tr_fmt!("{done}Refreshing the repository failed: {error}", done = done, error = error), true);
                            }
                        }
                    }
                    // Said after whatever the failed step said, so it is seen without hovering.
                    if let (Some(note), Some(notice)) = (history_note, self.notice.as_mut()) {
                        notice.text = format!("{} {note}", notice.text.trim_end());
                    }
                }
                Message::Diff { generation, title, result } => {
                    let Some(repo) = self.repos.iter_mut().find(|r| r.diff_generation == generation) else { continue };
                    repo.diff_loading = false;
                    repo.line_map = None;
                    match result {
                        Ok(lines) => repo.diff = Some(DiffContent::new(title, lines)),
                        Err(error) => {
                            repo.diff = None;
                            self.notify(error.to_string(), true);
                        }
                    }
                }
                Message::CommitFiles { generation, hash, result } => {
                    let Some(repo) = self.repos.iter_mut().find(|r| r.diff_generation == generation) else { continue };
                    if !matches!(&repo.selection, Selection::Commit { hash: h, .. } if *h == hash) {
                        continue;
                    }
                    match result {
                        Ok(files) => repo.commit_files = files,
                        Err(error) => self.notify(error.to_string(), true),
                    }
                }
                Message::StashFiles { path, hash, result } => {
                    let Some(repo) = self.repos.iter_mut().find(|r| r.path == path) else { continue };
                    if !matches!(&repo.selection, Selection::Stash { hash: h, .. } if *h == hash) {
                        continue;
                    }
                    repo.stash_files = Some((hash, result.map_err(|error| error.to_string())));
                }
                Message::FileSaved { result } => match result {
                    Ok(name) => self.notify(tr_fmt!("Saved {name}.", name = name), false),
                    Err(error) => self.notify(error.to_string(), true),
                },
            }
        }
    }

    fn record_result(&mut self, _index: usize, text: &str) {
        self.notify(text.to_string(), false);
    }

    /// Takes whatever the finished action recorded for undo. Returns the note for the notice when
    /// a failed step dropped older steps with it.
    fn take_record(&mut self, index: usize) -> Option<&'static str> {
        let record = self.recorded.lock().unwrap_or_else(|p| p.into_inner()).take();
        let repo = &mut self.repos[index];
        match record {
            Some(Recorded::Step(entry)) => repo.record_step(entry),
            Some(Recorded::Redo(entry)) => repo.push_redo(entry),
            Some(Recorded::Undo(entry)) => repo.push_undo_keep_redo(entry),
            Some(Recorded::HistoryFailed { redo }) => {
                if repo.clear_on_failure(redo) {
                    return Some(if redo {
                        tr("Older redo steps were cleared because the repository changed.")
                    } else {
                        tr("Older undo steps were cleared because the repository changed.")
                    });
                }
            }
            Some(Recorded::Discard(undo)) => {
                repo.discard_undo.retain(|older| older.path != undo.path);
                repo.discard_undo.push(undo);
                let excess = repo.discard_undo.len().saturating_sub(20);
                repo.discard_undo.drain(..excess);
            }
            // A message being written is kept, as with the commit template.
            Some(Recorded::SquashSummary(summary)) if repo.draft.is_empty() => repo.draft.summary = summary,
            Some(Recorded::SquashSummary(_)) => {}
            None => {}
        }
        None
    }

    fn apply(&mut self, index: usize, snapshot: Snapshot) {
        // A tab read in the background has not been opened by the person, so the recent list keeps
        // its order until it is switched to.
        if index == self.active {
            self.settings.remember(PathBuf::from(&snapshot.root_path));
        }
        let repo = &mut self.repos[index];
        repo.error = None;
        // A filter narrows the files of one branch; a different branch starts with the full list.
        if repo.snapshot.as_ref().is_some_and(|old| old.current_branch != snapshot.current_branch) {
            repo.change_filter.clear();
        }
        let branch_changed = repo.snapshot.as_ref().is_none_or(|old| old.current_branch != snapshot.current_branch);
        let dirty = !snapshot.status.is_empty();
        let colors = theme::GRAPH_COLOR_COUNT;
        repo.rows = if dirty {
            layout_with_working_tree(&snapshot.commits, snapshot.head_hash.as_deref(), colors)
        } else {
            layout(&snapshot.commits, snapshot.head_hash.as_deref(), colors)
        };
        repo.lanes = repo.rows.iter().map(|row| row.lane_count).max().unwrap_or(1);
        // A selected file stays open while it still has changes on its side, even when staging
        // part of it changed its status; it then shows its new status.
        if let Selection::Change { entry, staged } = &repo.selection {
            let same_file = |e: &&StatusEntry| e.path == entry.path && e.original_path == entry.original_path;
            let side = |e: &&StatusEntry| if *staged { e.is_staged() } else { e.is_unstaged() };
            let other_side = |e: &&StatusEntry| if *staged { e.is_unstaged() } else { e.is_staged() };
            if let Some(current) = snapshot.status.iter().filter(same_file).find(side) {
                repo.selection = Selection::Change { entry: current.clone(), staged: *staged };
            } else if let Some(moved) = snapshot.status.iter().filter(same_file).find(other_side) {
                // Staging or unstaging the whole file moved it to the other side; it stays open there.
                repo.selection = Selection::Change { entry: moved.clone(), staged: !*staged };
            }
        }
        // Keep the selection only while it still exists in the new state.
        let keep = match &repo.selection {
            Selection::None => true,
            Selection::WorkingTree => dirty,
            Selection::Change { entry, staged } => {
                snapshot.status.iter().any(|e| e == entry && (if *staged { e.is_staged() } else { e.is_unstaged() }))
            }
            Selection::Commit { hash, .. } | Selection::CommitFile { hash, .. } => snapshot.commits.iter().any(|c| &c.hash == hash),
            Selection::Stash { hash, .. } => snapshot.stashes.iter().any(|s| &s.hash == hash),
        };
        repo.marked.retain(|hash| snapshot.commits.iter().any(|c| &c.hash == hash));
        // Each checkout keeps its own commit message draft.
        let key = Settings::draft_key(&snapshot.root_path);
        let mut read_template = false;
        if repo.draft_key.as_deref() != Some(key.as_str()) {
            if let Some(old) = repo.draft_key.take() {
                if repo.draft.is_empty() || repo.draft_is_untouched_template() {
                    self.settings.drafts.remove(&old);
                } else {
                    self.settings.drafts.insert(old, repo.draft.clone());
                }
            }
            repo.draft = self.settings.drafts.get(&key).cloned().unwrap_or_default();
            repo.draft_key = Some(key);
            repo.draft_from_template = None;
            repo.amend = false;
            repo.change_filter.clear();
            // An empty draft starts from the checkout's commit template.
            read_template = repo.draft.is_empty();
        }
        let reload_change = matches!(repo.selection, Selection::Change { .. }) && keep;
        if index == self.active {
            for tool in &mut self.tools {
                tool.repository_changed(&snapshot);
            }
        }
        self.repos[index]
            .tag_details
            .retain(|name, (tip, _)| snapshot.tag_tips.get(name).is_some_and(|current| current.as_str() == tip.as_str()));
        let tracking = tracking_key(&snapshot);
        self.repos[index].lfs_paths.clear();
        self.repos[index].snapshot = Some(Arc::new(snapshot));
        self.start_stack_read(index);
        self.start_worktree_read(index);
        // The pull request is read for a new branch, and whenever a read is due.
        if branch_changed || self.repos[index].pr_checked_at.is_none() {
            self.refresh_pr_status(index);
        }
        if read_template {
            self.start_template_read(index);
        }
        // The signing setup is read once per load, so the commit box's Sign toggle needs no Git process per frame.
        if self.repos[index].signing.is_none() && self.repos[index].signing_read.is_none() {
            let path = self.repos[index].path.clone();
            let context = self.worker.context.clone();
            self.repos[index].signing_read = Some(Task::spawn(&context, move || GitClient::new().signing_setup(&path).unwrap_or_default()));
        }
        // Whether the checkout is shallow or limited to folders is read on every load, so a fetch
        // or checkout made from the menu is seen. It is file checks against the snapshot's Git
        // directory, so a refresh starts no Git process for it.
        let shape_path = self.repos[index].path.clone();
        let shape_git_dir = self.repos[index].snapshot.as_ref().and_then(|s| s.absolute_git_dir.clone());
        let shape_context = self.worker.context.clone();
        self.repos[index].shape_read =
            Some(Task::spawn(&shape_context, move || GitClient::new().repository_shape(&shape_path, shape_git_dir.as_deref())));
        // Bisect state and submodules are read alongside, without delaying the snapshot. The bar
        // keeps the last state until the new read arrives, so it does not vanish (and take its
        // buttons with it) on every refresh.
        let context = self.worker.context.clone();
        let path = self.repos[index].path.clone();
        let bisect_path = path.clone();
        // The snapshot says whether a bisect runs, so ordinary checkouts skip the Git read.
        let (bisecting, has_gitmodules) =
            self.repos[index].snapshot.as_ref().map_or((false, false), |snapshot| (snapshot.bisecting, snapshot.has_gitmodules));
        let previous_bisect = self.repos[index].bisect.take().and_then(|mut task| task.get().cloned().flatten());
        self.repos[index].bisect = Some(if bisecting {
            Task::spawn_with(&context, previous_bisect.map(Some), move || GitClient::new().bisect_status(&bisect_path).ok().flatten())
        } else {
            Task::ready(None)
        });
        let untracked: Vec<String> = self.repos[index]
            .snapshot
            .iter()
            .flat_map(|s| &s.status)
            .filter(|e| e.kind == nicegit_core::StatusKind::Untracked)
            .map(|e| e.path.clone())
            .collect();
        let changed: Vec<String> = self.repos[index].snapshot.iter().flat_map(|s| &s.status).map(|e| e.path.clone()).collect();
        let counts_path = path.clone();
        let tracking_path = path.clone();
        // The counts depend only on the tips in the key, so a refresh that moved none of them keeps
        // the previous read, whether it has arrived or is still on its way. An upstream whose tip
        // the snapshot does not list (gone, or not a listed branch) cannot be compared, so then the
        // counts are always read again.
        let tracking_unchanged = self.repos[index].branch_tracking.is_some()
            && tracking.iter().all(|(_, _, _, upstream_tip)| upstream_tip.is_some())
            && self.repos[index].branch_tracking_key.as_ref() == Some(&tracking);
        if !tracking_unchanged {
            let previous_tracking = self.repos[index].branch_tracking.take().and_then(|mut task| task.get().cloned().flatten());
            self.repos[index].branch_tracking = Some(Task::spawn_with(&context, previous_tracking.map(Some), move || {
                GitClient::new().branch_tracking(&tracking_path).ok()
            }));
            self.repos[index].branch_tracking_key = Some(tracking);
            #[cfg(test)]
            {
                self.repos[index].branch_tracking_reads += 1;
            }
        }
        // Without a .gitmodules file the listing is skipped: most repositories have no submodules,
        // and the listing costs two Git processes per refresh.
        self.repos[index].submodules = Some(if has_gitmodules {
            Task::spawn(&context, move || {
                #[cfg(test)]
                SUBMODULE_LISTINGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(path.clone());
                GitClient::new().submodules(&path).unwrap_or_default()
            })
        } else {
            Task::ready(Vec::new())
        });
        // The previous counts stay until the new ones arrive, so the numbers do not flicker.
        let previous = self.repos[index].line_counts.take().and_then(|mut task| task.get().cloned().flatten());
        self.repos[index].line_counts = Some(Task::spawn_with(&context, previous.map(Some), move || {
            GitClient::new().line_counts(&untracked, &changed, &counts_path).ok()
        }));
        if index != self.active {
            return;
        }
        if !keep {
            self.clear_selection();
        } else if reload_change {
            if let Selection::Change { entry, staged } = self.repos[index].selection.clone() {
                self.select_change(entry, staged);
            }
        }
        self.watch_active();
    }

    /// Reads the checkout's commit template in the background. Its message fills the draft when
    /// it arrives, if the draft is still empty.
    fn start_template_read(&mut self, index: usize) {
        let Some(key) = self.repos[index].draft_key.clone() else { return };
        let path = self.repos[index].path.clone();
        let context = self.worker.context.clone();
        let task = Task::spawn(&context, move || GitClient::new().commit_template(&path).ok().flatten());
        self.repos[index].template_read = Some((key, task));
    }

    /// Keeps each repository's signing setup once its background read arrives.
    fn receive_signing_setups(&mut self) {
        for repo in &mut self.repos {
            let Some(task) = repo.signing_read.as_mut() else { continue };
            if let Some(setup) = task.get().copied() {
                repo.signing = Some(setup);
                repo.signing_read = None;
            }
        }
    }

    /// Keeps each repository's shallow and sparse state once its background read arrives.
    fn receive_repository_shapes(&mut self) {
        for repo in &mut self.repos {
            let Some(task) = repo.shape_read.as_mut() else { continue };
            if let Some(shape) = task.get().copied() {
                repo.shape = Some(shape);
                repo.shape_read = None;
            }
        }
    }

    /// Keeps each repository's commit identity once its background read arrives.
    fn receive_identities(&mut self) {
        for repo in &mut self.repos {
            let Some(task) = repo.identity_read.as_mut() else { continue };
            if let Some(identity) = task.get().cloned() {
                repo.identity = Some(identity);
                repo.identity_read = None;
            }
        }
    }

    /// Starts reading the repository's commit identity, which the commit box and the Identity menu
    /// show. Read only on deliberate loads, a repository's first load, and after an action that
    /// changes the identity, so automatic refreshes start no Git process for it. The last value stays
    /// shown until the new read arrives.
    pub(crate) fn start_identity_read(&mut self, index: usize) {
        let path = self.repos[index].path.clone();
        let context = self.worker.context.clone();
        self.repos[index].identity_read = Some(Task::spawn(&context, move || GitClient::new().identity(&path)));
    }

    /// Copies each commit message that the commit menu asked for once it has been read. A read
    /// still pending when its repository is closed is dropped with that repository.
    fn receive_message_copies(&mut self, ctx: &egui::Context) {
        let mut results = Vec::new();
        for repo in &mut self.repos {
            let Some(task) = repo.message_copy.as_mut() else { continue };
            let Some(result) = task.get() else { continue };
            results.push(result.clone().map_err(|e| e.to_string()));
            repo.message_copy = None;
        }
        for result in results {
            match result {
                Ok(details) => {
                    ctx.copy_text(details.message);
                    self.notify(tr("Copied the commit message."), false);
                }
                Err(error) => self.notify(tr_fmt!("Could not read the commit message: {error}", error = error), true),
            }
        }
    }

    /// Fills each repository's empty draft with its commit template once the template has been
    /// read. A read for a checkout the repository has since left is dropped, and so is one for an
    /// amend, which fills the draft from HEAD instead.
    fn receive_templates(&mut self) {
        for repo in &mut self.repos {
            let Some((key, task)) = repo.template_read.as_mut() else { continue };
            if task.is_loading() {
                continue;
            }
            let template = task.peek().cloned().flatten();
            let key = key.clone();
            repo.template_read = None;
            if repo.draft_key.as_deref() != Some(key.as_str()) || !repo.draft.is_empty() || repo.amend {
                continue;
            }
            repo.draft_from_template = None;
            if let Some(template) = template {
                let draft = Draft::from_message(&template);
                repo.draft = draft.clone();
                repo.draft_from_template = Some(draft);
            }
        }
    }

    pub fn save_draft(&mut self) {
        let Some(repo) = self.repos.get(self.active) else { return };
        if let Some(key) = repo.draft_key.clone() {
            if repo.draft.is_empty() || repo.draft_is_untouched_template() {
                self.settings.drafts.remove(&key);
            } else {
                self.settings.drafts.insert(key, repo.draft.clone());
            }
        }
    }

    // MARK: Selection

    pub fn clear_selection(&mut self) {
        let Some(repo) = self.repo_mut() else { return };
        repo.selection = Selection::None;
        repo.diff = None;
        repo.details = None;
        repo.review = None;
        repo.line_map = None;
        repo.image_preview = None;
        repo.image_textures = None;
        repo.diff_options.selected.clear();
        repo.commit_files.clear();
        repo.stash_files = None;
        repo.commit_contents = None;
        repo.diff_generation = next_id();
        repo.diff_loading = false;
    }

    fn start_diff(&mut self) -> Option<(u64, PathBuf)> {
        let repo = self.repos.get_mut(self.active)?;
        repo.review = None;
        repo.line_map = None;
        repo.image_preview = None;
        repo.image_textures = None;
        repo.diff_options.selected.clear();
        repo.diff_generation = next_id();
        repo.diff_loading = true;
        Some((repo.diff_generation, repo.path.clone()))
    }

    /// Selects the working tree, listing its changes without opening a file: a file's diff
    /// takes the history's place, so it opens only when a file is chosen.
    pub fn select_working_tree(&mut self) {
        self.clear_selection();
        if let Some(repo) = self.repo_mut() {
            repo.selection = Selection::WorkingTree;
        }
    }

    /// Whether a file's diff is open. It fills the main area in place of the history.
    pub fn showing_diff(&self) -> bool {
        self.repo().is_some_and(|r| {
            matches!(
                r.selection,
                Selection::Change { .. } | Selection::Stash { .. } | Selection::Commit { file: Some(_), .. } | Selection::CommitFile { .. }
            )
        })
    }

    /// The files the open diff can step through, in the order they are listed: the Changes
    /// panel's unstaged then staged files, or the selected commit's files. Also the open file's
    /// place among them.
    fn diff_files(&self) -> Option<(Vec<Selection>, usize)> {
        let repo = self.repo()?;
        let files: Vec<Selection> = match &repo.selection {
            Selection::Change { .. } => {
                let status = &repo.snapshot.as_ref()?.status;
                let filter = repo.change_filter.as_str();
                let side = |staged: bool| {
                    let mut entries: Vec<&StatusEntry> = status
                        .iter()
                        .filter(|e| if staged { e.is_staged() } else { e.is_unstaged() })
                        .filter(|e| crate::ui::changes::matches_filter(e, filter))
                        .collect();
                    entries.sort_by_key(|e| e.path.to_lowercase());
                    entries.into_iter().map(move |e| Selection::Change { entry: e.clone(), staged })
                };
                side(false).chain(side(true)).collect()
            }
            Selection::Commit { hash, file: Some(_) } => {
                repo.commit_files.iter().map(|(_, path)| Selection::Commit { hash: hash.clone(), file: Some(path.clone()) }).collect()
            }
            Selection::Stash { hash, file: Some(_) } => match &repo.stash_files {
                Some((listed, Ok(files))) if listed == hash => {
                    files.iter().map(|file| Selection::Stash { hash: hash.clone(), file: Some(file.path.clone()) }).collect()
                }
                _ => return None,
            },
            _ => return None,
        };
        let same = |candidate: &Selection| match (candidate, &repo.selection) {
            (Selection::Change { entry: a, staged: x }, Selection::Change { entry: b, staged: y }) => {
                a.path == b.path && a.original_path == b.original_path && x == y
            }
            (a, b) => a == b,
        };
        let position = files.iter().position(same)?;
        Some((files, position))
    }

    /// Where the open file sits among the files it can step through, as (position, count).
    pub fn diff_file_position(&self) -> Option<(usize, usize)> {
        self.diff_files().map(|(files, position)| (position, files.len()))
    }

    /// Opens the next file (`step` 1) or the previous one (-1) in the list the open diff came
    /// from, if there is one.
    pub fn step_diff_file(&mut self, step: isize) {
        let Some((files, position)) = self.diff_files() else { return };
        let Some(target) = position.checked_add_signed(step).and_then(|index| files.get(index)).cloned() else { return };
        match target {
            Selection::Change { entry, staged } => self.select_change(entry, staged),
            Selection::Commit { hash, file } => self.select_commit_file(hash, file),
            Selection::Stash { hash, file } => {
                if let Some(stash) = self.stash_for(&hash) {
                    self.select_stash_file(stash, file);
                }
            }
            _ => {}
        }
    }

    /// Fetches, then offers to merge the current branch's upstream or rebase onto it.
    pub fn integrate_upstream(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.fetch();
        self.integrate_after_fetch = self.busy.is_some();
    }

    /// The current branch's upstream, as a remote branch from the latest refresh.
    pub(crate) fn upstream_branch(&self) -> Option<Branch> {
        let snapshot = self.snapshot()?;
        let current = snapshot.branches.iter().find(|b| b.is_current && !b.is_remote)?;
        let upstream = current.upstream.as_deref()?;
        snapshot.branches.iter().find(|b| b.is_remote && format!("refs/{}", b.name) == upstream).cloned()
    }

    /// Stages the open file, or unstages it when its staged side is open. A conflicted file is
    /// left for the conflict editor, as in the Changes panel.
    pub fn toggle_stage_open_file(&mut self) {
        let Some(Selection::Change { entry, staged }) = self.repo().map(|r| r.selection.clone()) else { return };
        if entry.kind == nicegit_core::StatusKind::Conflicted {
            return;
        }
        if staged {
            self.act_index("Unstage", move |client, path| client.unstage(&entry, path).map(|_| None));
        } else {
            self.act_index("Stage", move |client, path| client.stage(&entry.path, path).map(|_| None));
        }
    }

    /// Closes the open diff and returns to the history, keeping the commit or the working tree
    /// it came from selected.
    pub fn close_diff(&mut self) {
        match self.repo().map(|r| r.selection.clone()) {
            Some(Selection::Commit { hash, file: Some(_) }) | Some(Selection::CommitFile { hash, .. }) => self.select_commit(hash),
            Some(Selection::Stash { hash, file: Some(_) }) => {
                if let Some(stash) = self.stash_for(&hash) {
                    self.select_stash_file(stash, None);
                }
            }
            Some(Selection::Change { .. }) => self.select_working_tree(),
            _ => self.clear_selection(),
        }
    }

    /// The diff options the settings choose: whitespace and context lines.
    fn diff_request(&self) -> DiffRequest {
        DiffRequest { ignore_whitespace: self.settings.ignore_whitespace, context: self.settings.diff_context.context() }
    }

    pub fn select_change(&mut self, entry: StatusEntry, staged: bool) {
        let request = self.diff_request();
        // A refresh reloads the same change; its previous review stays until the new one arrives,
        // so the buttons of its lines do not vanish with each refresh. Staging re-reads the review
        // and refuses when the file has changed, so a previous review cannot act on newer content.
        let previous = self
            .repo_mut()
            .and_then(|repo| repo.review.take())
            .and_then(|mut task| task.get().cloned())
            .filter(|review| matches!(review, Ok(review) if review.path == entry.path && review.staged == staged));
        let Some((generation, path)) = self.start_diff() else { return };
        let repo = self.repo_mut().expect("active repository");
        repo.commit_files.clear();
        repo.details = None;
        repo.selection = Selection::Change { entry: entry.clone(), staged };
        let title = entry.path.clone();
        // New files can be staged line by line too; an untracked folder has no lines.
        if !request.ignore_whitespace && !entry.path.ends_with('/') {
            // A review carries the same lines as the diff, plus what staging single lines needs.
            let (review_path, file) = (path.clone(), entry.path.clone());
            let context = self.worker.context.clone();
            self.repo_mut().expect("active repository").review =
                Some(Task::spawn_with(&context, previous, move || GitClient::new().file_review(&file, staged, &review_path)));
        }
        if crate::tools::compare::is_image(&entry.path) {
            // An image's versions: the index against the working file, or HEAD (under its old
            // name, for a rename) against the index once staged.
            let (preview_path, preview_entry) = (path.clone(), entry.clone());
            self.load_image_preview(move |client| {
                let entry = preview_entry;
                if staged {
                    let old = entry.original_path.as_deref().unwrap_or(&entry.path);
                    let head = client.file_bytes_at(Some("HEAD"), old, &preview_path).unwrap_or(None);
                    Ok((head, client.index_bytes(&entry.path, &preview_path)?))
                } else {
                    Ok((client.index_bytes(&entry.path, &preview_path)?, client.file_bytes_at(None, &entry.path, &preview_path)?))
                }
            });
        }
        self.worker.diff(generation, title, move |client| client.diff_with(&entry, staged, request, &path));
    }

    /// Reads both versions of an image whose change is open, in the background, to show them
    /// in place of Git's note that the binary file differs.
    fn load_image_preview(
        &mut self,
        read: impl FnOnce(&GitClient) -> nicegit_core::Result<(Option<Vec<u8>>, Option<Vec<u8>>)> + Send + 'static,
    ) {
        let context = self.worker.context.clone();
        let Some(repo) = self.repo_mut() else { return };
        repo.image_preview = Some(Task::spawn(&context, move || {
            read(&GitClient::new()).map(|(before, after)| crate::tools::compare::ImagePair::read(before, after)).map_err(|e| e.to_string())
        }));
    }

    pub fn select_commit(&mut self, hash: String) {
        let request = self.diff_request();
        let Some((generation, path)) = self.start_diff() else { return };
        let context = self.worker.context.clone();
        let repo = self.repo_mut().expect("active repository");
        repo.commit_files.clear();
        repo.selection = Selection::Commit { hash: hash.clone(), file: None };
        repo.scroll_to_selection = true;
        let (details_path, details_hash) = (path.clone(), hash.clone());
        repo.details = Some(Task::spawn(&context, move || GitClient::new().commit_details(&details_hash, &details_path)));
        self.worker.commit_files(generation, path.clone(), hash.clone());
        // Line counts for the commit's files, read once per commit.
        let repo = self.repo_mut().expect("active repository");
        if repo.commit_line_counts.as_ref().is_none_or(|(counted, _)| *counted != hash) {
            let (counts_path, counts_hash) = (path.clone(), hash.clone());
            let task = Task::spawn(&context, move || GitClient::new().commit_line_counts(&counts_hash, &counts_path).ok());
            repo.commit_line_counts = Some((hash.clone(), task));
        }
        let title = tr_fmt!("Commit {hash}", hash = short(&hash));
        self.worker.diff(generation, title, move |client| client.commit_diff_with(&hash, None, request, &path));
    }

    /// Selects the checkout's own commit, wherever it is in the history. An unborn checkout has
    /// no commit, so nothing happens.
    pub fn go_to_head(&mut self) {
        let Some(head) = self.snapshot().and_then(|s| s.head_hash.clone()) else { return };
        self.select_commit(head);
    }

    /// Selects the current branch's upstream tip, when that commit is among the loaded history.
    pub fn go_to_upstream(&mut self) {
        let Some(snapshot) = self.snapshot() else { return };
        let Some(upstream) = snapshot.upstream.clone() else { return };
        let Some(tip) = self.upstream_branch().map(|branch| branch.tip) else {
            self.notify(format!("{upstream} isn't among this repository's branches, so its latest commit is unknown."), true);
            return;
        };
        let loaded = snapshot.commits.iter().any(|commit| commit.hash == tip);
        if loaded {
            self.select_commit(tip);
        } else {
            self.notify(
                format!("{upstream}'s latest commit isn't in the loaded history. Load older history or search all history to find it."),
                false,
            );
        }
    }

    pub fn select_commit_file(&mut self, hash: String, file: Option<String>) {
        let request = self.diff_request();
        let Some((generation, path)) = self.start_diff() else { return };
        let repo = self.repo_mut().expect("active repository");
        repo.selection = Selection::Commit { hash: hash.clone(), file: file.clone() };
        let title = file.clone().unwrap_or_else(|| tr_fmt!("Commit {hash}", hash = short(&hash)));
        if let Some(image) = file.clone().filter(|file| crate::tools::compare::is_image(file)) {
            // The image as its parent had it, against the commit's version.
            let (preview_path, commit) = (path.clone(), hash.clone());
            self.load_image_preview(move |client| {
                let before = client.file_bytes_at(Some(&format!("{commit}^")), &image, &preview_path).unwrap_or(None);
                Ok((before, client.file_bytes_at(Some(&commit), &image, &preview_path)?))
            });
        }
        self.worker.diff(generation, title, move |client| client.commit_diff_with(&hash, file.as_deref(), request, &path));
    }

    /// Lists the selected commit's tree in the background for the All files view, unless it is
    /// already listed or listing. The listing is kept for the commit until another one is shown.
    pub fn ensure_commit_tree(&mut self, hash: &str) {
        let context = self.worker.context.clone();
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        if repo.commit_tree.as_ref().is_some_and(|tree| tree.hash == hash) {
            return;
        }
        let (directory, listed) = (repo.path.clone(), hash.to_string());
        let listing = Task::spawn(&context, move || GitClient::new().commit_tree(&listed, &directory));
        repo.commit_tree = Some(CommitTree { hash: hash.to_string(), listing, index: None });
    }

    /// Discards the commit's tree listing so a failed one is listed again.
    pub fn relist_commit_tree(&mut self) {
        if let Some(repo) = self.repo_mut() {
            repo.commit_tree = None;
        }
    }

    /// Shows one file as it was at a commit, in place of the history. The file is read in the
    /// background. A large file is read only when `open_anyway` is set. Its object is taken from
    /// the commit's listing, so the file must be listed there.
    pub fn select_commit_contents(&mut self, hash: String, path: String, open_anyway: bool) {
        let Some(entry) = self.repo_mut().and_then(|repo| listed_entry(repo, &hash, &path)) else {
            self.notify(tr("That file is not listed for this commit. Select the commit again."), true);
            return;
        };
        let context = self.worker.context.clone();
        let Some(repo) = self.repo_mut() else { return };
        // A file read in the background takes the diff's place, so a diff still loading is dropped.
        repo.diff_generation = next_id();
        repo.diff_loading = false;
        repo.selection = Selection::CommitFile { hash, path };
        repo.commit_contents = Some(if entry.submodule {
            Task::ready(Ok(nicegit_core::commit_tree::FileView::Submodule(entry.object)))
        } else {
            let (directory, object) = (repo.path.clone(), entry.object.clone());
            Task::spawn(&context, move || GitClient::new().file_view(&object, open_anyway, &directory))
        });
    }

    /// Asks where to save a file as it was at a commit, then writes it there in the background.
    pub fn save_commit_file_copy(&mut self, hash: &str, path: &str) {
        let Some(repo) = self.repo() else { return };
        let directory = repo.path.clone();
        let name = Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
        let Some(destination) = crate::file_dialog::save_file(tr("Save a copy"), &name) else { return };
        self.worker.save_copy(directory, hash.to_string(), path.to_string(), destination);
    }

    /// Selects a stash from the sidebar: its whole diff, with its files listed in the inspector.
    pub fn select_stash(&mut self, stash: Stash) {
        // Listed afresh for each stash chosen here, so a listing that failed is tried again.
        if let Some(repo) = self.repo_mut() {
            repo.stash_files = None;
        }
        self.select_stash_file(stash, None);
    }

    /// Shows a stash's whole diff, or one of its files, listing the files if they are not yet known.
    pub fn select_stash_file(&mut self, stash: Stash, file: Option<String>) {
        let request = self.diff_request();
        // A file's diff depends on whether it is untracked, so its listed entry is needed.
        let entry = match &file {
            None => None,
            Some(name) => {
                let listed = self.repo().and_then(|r| match &r.stash_files {
                    Some((hash, Ok(files))) if *hash == stash.hash => files.iter().find(|f| &f.path == name).cloned(),
                    _ => None,
                });
                let Some(entry) = listed else {
                    self.notify(tr("That file is not listed for this stash. Select the stash again."), true);
                    return;
                };
                Some(entry)
            }
        };
        let Some((generation, path)) = self.start_diff() else { return };
        let repo = self.repo_mut().expect("active repository");
        repo.commit_files.clear();
        repo.details = None;
        repo.selection = Selection::Stash { hash: stash.hash.clone(), file: file.clone() };
        let listing = !matches!(&repo.stash_files, Some((hash, _)) if *hash == stash.hash);
        if listing {
            self.worker.stash_files(path.clone(), stash.clone());
        }
        let title = match &file {
            Some(name) => name.clone(),
            None => format!("{} · {}", stash.reference, stash.message),
        };
        self.worker.diff(generation, title, move |client| match entry {
            Some(entry) => client.stash_file_diff(&stash, &entry, request, &path),
            None => client.stash_diff_with(&stash, request, &path),
        });
    }

    /// The stash with this hash, as the latest refresh listed it.
    fn stash_for(&self, hash: &str) -> Option<Stash> {
        self.snapshot()?.stashes.iter().find(|stash| stash.hash == hash).cloned()
    }

    /// Reloads whatever diff is showing, for example after a diff option changes.
    pub fn reload_diff(&mut self) {
        let Some(repo) = self.repo() else { return };
        match repo.selection.clone() {
            Selection::Change { entry, staged } => self.select_change(entry, staged),
            Selection::Commit { hash, file } => self.select_commit_file(hash, file),
            Selection::Stash { hash, file } => {
                if let Some(stash) = self.stash_for(&hash) {
                    self.select_stash_file(stash, file);
                }
            }
            _ => {}
        }
    }

    // MARK: Actions

    pub fn checkout(&mut self, branch: Branch) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        if snapshot.operation.is_some() {
            self.notify(tr("Finish or abort the current Git operation before switching branches."), true);
            return;
        }
        let expected = snapshot.current_branch.clone();
        let head = snapshot.head_hash.clone();
        let name = branch.display_name();
        self.act(
            &tr_fmt!("Switch to {name}", name = name),
            self.guard_rewrite(move |client, path| {
                let stashed = if branch.is_remote {
                    client.checkout_remote(&branch, &snapshot.remotes, &expected, head.as_deref(), path)?
                } else {
                    client.checkout(&branch, &expected, head.as_deref(), path)?
                };
                Ok(Some(if stashed {
                    tr_fmt!(
                        "Switched to {name}. Your uncommitted changes were saved in a stash; apply it from Stashes when you need them.",
                        name = name
                    )
                } else {
                    tr_fmt!("Switched to {name}.", name = name)
                }))
            }),
        );
    }

    pub fn commit(&mut self) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let Some(repo) = self.repo() else { return };
        let message = repo.draft.message();
        let skip = repo.skip_hooks;
        let sign = repo.sign_override;
        if repo.amend {
            let Some(head) = snapshot.head_hash.clone() else { return };
            let branch = snapshot.current_branch.clone();
            self.act_recording_detail("Amend", "Amend", summary_of(&message), move |client, path| {
                client.amend_with_options(&message, &branch, &head, skip, sign, path).map(|_| Some(tr("Amended the last commit.").into()))
            });
        } else {
            self.act_recording_detail("Commit", "Commit", summary_of(&message), move |client, path| {
                client.commit_with_options(&message, skip, sign, path).map(|_| None)
            });
        }
        if self.busy.is_some() {
            if let Some(repo) = self.repo_mut() {
                repo.sent_draft = Some(std::mem::take(&mut repo.draft));
                repo.sent_sign = repo.sign_override.take();
                repo.amend = false;
                repo.skip_hooks = false;
            }
            self.save_draft();
        }
    }

    /// Commits the staged changes as a fixup for `target`, from its graph menu. Git writes the message
    /// from the target's subject, so the commit box's message is left as it is. The branch and HEAD
    /// are those the menu showed, and the commit box's hook and signing choices apply once, as for a
    /// commit. The commit is recorded for Undo as a commit is.
    pub fn commit_fixup(&mut self, target: String, subject: String, branch: String, head: Option<String>) {
        if !self.idle() {
            return;
        }
        let Some(head) = head else { return };
        let Some((skip, sign)) = self.repo().map(|repo| (repo.skip_hooks, repo.sign_override)) else { return };
        let short: String = target.chars().take(7).collect();
        self.act_recording_detail(tr("Fixup commit"), "Commit", Some(format!("fixup! {subject}")), move |client, path| {
            client
                .commit_fixup(&target, &branch, &head, skip, sign, path)
                .map(|_| Some(tr_fmt!("Committed a fixup for {short}. An interactive rebase can fold it in.", short = short)))
        });
        if self.busy.is_some() {
            if let Some(repo) = self.repo_mut() {
                repo.sign_override = None;
                repo.skip_hooks = false;
            }
        }
    }

    /// Makes a commit that a Git hook stopped, again with hooks skipped, as the notice offers.
    /// Refused when the branch or HEAD changed since the commit stopped, so it lands only on the
    /// checkout the notice described.
    pub fn commit_without_hooks(&mut self, retry: HookRetry) {
        if !self.idle() {
            return;
        }
        let Some(snapshot) = self.snapshot().cloned() else { return };
        if snapshot.current_branch != retry.branch || snapshot.head_hash != retry.head {
            self.notify(
                tr("The branch changed after the commit stopped, so nothing was committed. Review the commit and commit again."),
                true,
            );
            return;
        }
        let Some(message) = self.repo().map(|repo| repo.draft.message()) else { return };
        let sign = retry.sign;
        match retry.kind {
            HookCommit::Commit => {
                self.act_recording_detail("Commit", "Commit", summary_of(&message), move |client, path| {
                    client.commit_with_options(&message, true, sign, path).map(|_| None)
                });
            }
            HookCommit::Amend => {
                let Some(head) = retry.head.clone() else { return };
                let branch = retry.branch.clone();
                self.act_recording_detail("Amend", "Amend", summary_of(&message), move |client, path| {
                    client
                        .amend_with_options(&message, &branch, &head, true, sign, path)
                        .map(|_| Some(tr("Amended the last commit.").into()))
                });
            }
            HookCommit::CommitAndPush => {
                self.act_recording_detail("Commit and push", "Commit", summary_of(&message), move |client, path| {
                    client
                        .commit_and_push_with_options(&message, &snapshot, true, sign, path)
                        .map(|_| Some(tr("Committed and pushed.").into()))
                });
            }
        }
        if self.busy.is_some() {
            if let Some(repo) = self.repo_mut() {
                repo.sent_draft = Some(std::mem::take(&mut repo.draft));
                repo.sent_sign = sign;
                repo.amend = false;
            }
            self.save_draft();
        }
    }

    /// Whether every change can be staged and committed in one step: a summary is written,
    /// nothing is staged yet, there are changes, none is a conflict, and this is not an amend.
    pub fn can_stage_all_and_commit(&self) -> bool {
        let (Some(snapshot), Some(repo)) = (self.snapshot(), self.repo()) else { return false };
        self.idle()
            && !repo.amend
            && !repo.draft.summary.trim().is_empty()
            && !repo.draft_is_untouched_template()
            && snapshot.staged_count() == 0
            && !snapshot.status.is_empty()
            && !snapshot.status.iter().any(|e| e.kind == nicegit_core::StatusKind::Conflicted)
    }

    /// Stages every change, as Stage All Changes does, and commits it with the draft message.
    pub fn stage_all_and_commit(&mut self) {
        if !self.can_stage_all_and_commit() {
            return;
        }
        let Some((message, skip, sign)) = self.repo().map(|repo| (repo.draft.message(), repo.skip_hooks, repo.sign_override)) else {
            return;
        };
        let count = self.snapshot().map_or(0, |s| s.status.len());
        self.act_recording_detail("Commit", "Commit", summary_of(&message), move |client, path| {
            client.stage_all(path)?;
            client
                .commit_with_options(&message, skip, sign, path)
                .map(|_| Some(tr_count("Staged and committed 1 file.", "Staged and committed {count} files.", count)))
        });
        if self.busy.is_some() {
            if let Some(repo) = self.repo_mut() {
                repo.sent_draft = Some(std::mem::take(&mut repo.draft));
                repo.sent_sign = repo.sign_override.take();
                repo.skip_hooks = false;
            }
            self.save_draft();
        }
    }

    /// Commits the staged changes and pushes the new commit to the branch's upstream.
    pub fn commit_and_push(&mut self) {
        if !self.can_commit_and_push() {
            return;
        }
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let Some((message, skip, sign)) = self.repo().map(|repo| (repo.draft.message(), repo.skip_hooks, repo.sign_override)) else {
            return;
        };
        self.act_recording_detail("Commit and push", "Commit", summary_of(&message), move |client, path| {
            client.commit_and_push_with_options(&message, &snapshot, skip, sign, path).map(|_| Some(tr("Committed and pushed.").into()))
        });
        if self.busy.is_some() {
            if let Some(repo) = self.repo_mut() {
                repo.sent_draft = Some(std::mem::take(&mut repo.draft));
                repo.sent_sign = repo.sign_override.take();
                repo.skip_hooks = false;
            }
            self.save_draft();
        }
    }

    /// Whether a commit can be made and pushed: the branch has an upstream and this is not an amend.
    pub fn can_commit_and_push(&self) -> bool {
        self.can_commit() && self.repo().is_some_and(|repo| !repo.amend) && self.snapshot().is_some_and(|s| s.upstream.is_some())
    }

    pub fn can_commit(&self) -> bool {
        let (Some(snapshot), Some(repo)) = (self.snapshot(), self.repo()) else { return false };
        self.idle()
            && !repo.draft.summary.trim().is_empty()
            && !repo.draft_is_untouched_template()
            && (snapshot.staged_count() > 0 || repo.amend)
            && !snapshot.status.iter().any(|e| e.kind == nicegit_core::StatusKind::Conflicted)
    }

    /// Pulls with the strategy Settings chooses.
    pub fn pull(&mut self) {
        let strategy = self.settings.pull_setting.strategy();
        self.pull_using(strategy);
    }

    /// Pulls with `strategy`, or, when `None`, with the strategy Git's configuration names. The
    /// configuration is read when the pull runs, on the same checkout the pull then checks.
    pub fn pull_using(&mut self, strategy: Option<PullStrategy>) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let branch = snapshot.is_on_branch().then(|| snapshot.current_branch.clone());
        self.act_recording_detail(
            "Pull",
            "Pull",
            branch,
            self.guard_rewrite(move |client, path| {
                let strategy = match strategy {
                    Some(strategy) => strategy,
                    None => client.configured_pull_strategy(&snapshot.current_branch, path)?,
                };
                client.pull(&snapshot, strategy, path).map(|_| Some(tr("Pulled the latest changes.").into()))
            }),
        );
    }

    pub fn push(&mut self) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        if snapshot.upstream.is_none() {
            let remote = snapshot.remotes.iter().find(|r| *r == "origin").or(snapshot.remotes.first()).cloned();
            match remote {
                Some(remote) => self.dialog = Some(Dialog::Publish { remote }),
                None => self.notify(tr("Add a remote in Repository Settings before pushing."), true),
            }
            return;
        }
        self.act("Push", move |client, path| client.push(&snapshot, path).map(|_| Some(tr("Pushed.").into())));
    }

    pub fn fetch(&mut self) {
        self.act("Fetch", |client, path| client.fetch(path).map(|_| Some(tr("Fetched from all remotes.").into())));
    }

    /// Fetches one remote. The fetch addresses shown in the snapshot are passed to Git, so the fetch
    /// is refused if the remote no longer has them.
    pub fn fetch_remote(&mut self, remote: String) {
        let Some(snapshot) = self.snapshot() else { return };
        let addresses = snapshot.remote_fetch_addresses.get(&remote).cloned().unwrap_or_default();
        let label = format!("{REMOTE_FETCH_PREFIX}{remote}");
        let notice = tr_fmt!("Fetched {remote}.", remote = remote);
        self.act(&label, move |client, path| client.fetch_remote(&remote, &addresses, path).map(|_| Some(notice)));
    }

    /// Undoes the newest recorded step; its inverse becomes the newest redo step.
    pub fn undo(&mut self) {
        self.step_history(false);
    }

    /// Redoes the newest undone step; its inverse becomes the newest undo step.
    pub fn redo(&mut self) {
        self.step_history(true);
    }

    /// Takes the newest step from the undo or redo stack and applies it. The step leaves its stack
    /// only once its action starts, so a refused action leaves both stacks as they were.
    fn step_history(&mut self, redo: bool) {
        if self.busy.is_some() {
            return;
        }
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing before changing the repository."), true);
            return;
        }
        let Some(repo) = self.repo_mut() else { return };
        let entry = if redo { repo.pop_redo() } else { repo.pop_undo() };
        let Some(entry) = entry else { return };
        self.apply_history(entry, redo);
    }

    fn apply_history(&mut self, entry: HistoryEntry, redo: bool) {
        let slot = self.recorded.clone();
        let verb = if redo { tr("Redo") } else { tr("Undo") };
        let label = tr_fmt!("{verb} {title}", verb = verb, title = entry.title.to_lowercase());
        // A soft reset moves only HEAD. Even when redoing a commit with
        // thousands of staged files, it cannot replace a working file.
        let keep_days = match &entry.step {
            UndoStep::BranchMove { mode: UndoMode::Soft, .. } => None,
            _ => self.rewrite_keep_days(),
        };
        self.act(
            &label,
            autosnapshot::before_rewrite(keep_days, move |client, path| match client.undo_step(&entry.step, path) {
                Ok(step) => {
                    let inverse = HistoryEntry { title: entry.title.clone(), detail: entry.detail.clone(), step };
                    // Undoing offers the inverse as a redo; redoing offers it as an undo, and the redo steps not yet
                    // applied stay.
                    let record = if redo { Recorded::Undo(inverse) } else { Recorded::Redo(inverse) };
                    *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(record);
                    Ok(Some(format!("{verb}: {}.", entry.title.to_lowercase())))
                }
                Err(error) => {
                    // Older steps in this stack assume the state this one would have produced.
                    *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Recorded::HistoryFailed { redo });
                    Err(error)
                }
            }),
        );
    }

    /// Reverses the last discard, if the file has not changed since.
    pub fn undo_discard(&mut self) {
        let Some(undo) = self.repo_mut().and_then(|r| r.discard_undo.pop()) else { return };
        let name = undo.path.clone();
        self.act(
            tr("Undo discard"),
            self.guard_rewrite(move |client, path| {
                client.undo_discard(&undo, path).map(|_| Some(tr_fmt!("Restored your changes to {name}.", name = name)))
            }),
        );
    }

    pub fn confirm(&mut self, title: impl Into<String>, message: impl Into<String>, button: impl Into<String>, pending: Pending) {
        self.dialog = Some(Dialog::Confirm { title: title.into(), message: message.into(), button: button.into(), pending });
    }

    // MARK: Tools

    pub fn open_tool(&mut self, tool: Box<dyn ToolWindow>) {
        let id = tool.id();
        if let Some(index) = self.tools.iter().position(|open| open.id() == id) {
            if self.tools[index].has_unsaved_changes() {
                return;
            }
            self.tools.remove(index);
        }
        self.tools.push(tool);
    }

    /// Opens the worktree at `worktree` in a new tab, then starts `program` with `args` in a new
    /// terminal tab there. The agent is started only when the worktree is the repository now shown,
    /// so a failed open starts nothing. Tests record the launch instead of starting a program.
    pub fn launch_agent(&mut self, ctx: &egui::Context, worktree: PathBuf, program: &str, args: &[String]) {
        if self.busy.is_some() {
            self.notify(tr("Wait for the current action to finish."), true);
            return;
        }
        let wanted = strip_verbatim(worktree.canonicalize().unwrap_or_else(|_| worktree.clone()));
        self.open(worktree);
        let Some(path) = self.repo().map(|repo| repo.path.clone()) else { return };
        if path != wanted {
            return;
        }
        #[cfg(test)]
        {
            let _ = ctx;
            self.agent_launches.push((path, program.to_string(), args.to_vec()));
        }
        #[cfg(not(test))]
        {
            crate::tools::terminal::start_program_tab(ctx, &path, program, args);
            if self.terminal.is_none() {
                self.terminal = Some(crate::tools::terminal::TerminalWindow::new(ctx, path));
            }
        }
    }

    /// Opens Create pull request for the local branch `name`, when its upstream is a GitHub or
    /// GitLab branch; otherwise says how to make it one.
    pub fn create_pull_request_for(&mut self, name: &str) {
        let target = self.snapshot().and_then(|snapshot| {
            let branch = snapshot.branches.iter().find(|branch| !branch.is_remote && branch.name == name)?;
            crate::git_ext::pull_request_target(snapshot, branch, self.settings.listed_hosts()).map(|_| branch.clone())
        });
        match target {
            Some(branch) => {
                let context = self.worker.context.clone();
                self.open_pull_request(&context, &branch);
            }
            None => self
                .notify(tr_fmt!("Publish {branch} to a GitHub or GitLab remote first, then create its pull request.", branch = name), true),
        }
    }

    pub fn has_unsaved_editor(&self) -> bool {
        self.tools.iter().any(|tool| tool.has_unsaved_changes())
    }

    /// The diff and merge tools configured for the active repository, as last read. Empty until the
    /// first read arrives, so menus offer no tool until then.
    pub fn active_external_tools(&mut self) -> ExternalTools {
        self.repos
            .get_mut(self.active)
            .and_then(|repo| repo.external_tools.as_mut())
            .and_then(|task| task.get().cloned())
            .unwrap_or_default()
    }

    /// Opens a changed file in the configured diff tool. The tool runs beside NiceGit, and nothing
    /// in the repository changes, so this does not wait for an action to finish.
    pub fn open_in_diff_tool(&mut self, path: &str, staged: bool) {
        let Some(repo) = self.repos.get(self.active) else { return };
        let directory = repo.path.clone();
        if let Err(error) = GitClient::new().open_in_difftool(path, staged, &directory) {
            self.notify(error.to_string(), true);
        }
    }

    /// Opens a conflicted file in the configured merge tool. It runs as an action, which refuses
    /// while another runs or the editor has unsaved text, and it starts the tool without waiting, so
    /// the action ends at once. When the tool closes, the repository is reread (see `poll_merge_tool`).
    pub fn open_in_merge_tool(&mut self, path: &str, ctx: &egui::Context) {
        if self.busy.is_some() {
            self.notify(tr("Wait for the current action to finish."), true);
            return;
        }
        if self.has_unsaved_editor() || self.tools.iter().any(|tool| tool.has_unsaved_text_for(path)) {
            self.notify(tr("Save or close the file you are editing before opening the merge tool."), true);
            return;
        }
        if self.merge_tool_exit.is_some() {
            self.notify(tr("A merge tool is already open. Close it first."), true);
            return;
        }
        let (sender, receiver) = channel();
        self.merge_tool_exit = Some((path.to_string(), receiver));
        let file = path.to_string();
        let ctx = ctx.clone();
        let notice = tr_fmt!("Opened the merge tool for {path}.", path = path);
        self.act(&tr_fmt!("Resolve {path} in merge tool", path = path), move |client, repo| {
            client.open_in_mergetool(&file, repo, move |status| {
                // The sender is dropped with this closure, so a tool that never started is seen as closed.
                let _ = sender.send(status);
                ctx.request_repaint();
            })?;
            Ok(Some(notice))
        });
    }

    /// Once the merge tool has closed, rereads the repository, since the tool may have resolved the
    /// conflict. A conflict editor for that file holds the old text, so it closes unless it has
    /// unsaved edits. Waits for any running action first, so the reread is not refused.
    fn poll_merge_tool(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let Some((_, receiver)) = self.merge_tool_exit.as_ref() else { return };
        let outcome = match receiver.try_recv() {
            Ok(status) => Some(status),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some((path, _)) = self.merge_tool_exit.take() else { return };
        let editor_id = format!("conflict:{path}");
        self.tools.retain(|tool| tool.id() != editor_id || tool.has_unsaved_text_for(&path));
        self.load(false);
        match outcome {
            Some(Ok(status)) if status.success() => self.notify(tr_fmt!("Closed the merge tool for {path}.", path = path), false),
            Some(Ok(_)) => self.notify(tr_fmt!("The merge tool for {path} exited without resolving it.", path = path), false),
            Some(Err(error)) => self.notify(tr_fmt!("Could not wait for the merge tool: {error}", error = error), true),
            None => {}
        }
    }

    fn tool_windows(&mut self, ctx: &egui::Context) {
        let Some(repo) = self.repos.get(self.active) else { return };
        let (Some(snapshot), path) = (repo.snapshot.clone(), repo.path.clone()) else { return };
        let idle = self.busy.is_none();
        let image_mode = self.settings.image_diff_mode;
        let editor_unsaved = self.has_unsaved_editor();
        let keep_days = self.rewrite_keep_days();
        let external = self.active_external_tools();
        let request = self.diff_request();
        let mut requests = Vec::new();
        let mut closed = Vec::new();
        let mut blocked_close = false;
        let checks = self.shown_requests();
        for (index, tool) in self.tools.iter_mut().enumerate() {
            let mut open = true;
            // Windows stay within the app window, so their buttons are never off-screen.
            let screen = ctx.content_rect();
            // Forms, lists, sectioned tools and wide comparisons have consistent widths.
            let wanted = tool.default_size();
            let key = tool.id();
            let width = if wanted.x <= 600. {
                620.
            } else if wanted.x <= 840. {
                832.
            } else if wanted.x <= 960. {
                952.
            } else {
                1060.
            };
            let size = egui::vec2(width, wanted.y + 68.).min(screen.size() - egui::vec2(40.0, 60.0));
            let window_id = egui::Id::unique(("tool", key));
            let title = tool.title();
            egui::Window::new(title.as_str())
                .frame(crate::ui::windows::frame(ctx))
                .id(window_id)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(screen.center())
                .default_size(size)
                .max_size(screen.size() - egui::vec2(20.0, 40.0))
                .constrain(true)
                .collapsible(false)
                .resizable(true)
                .open(&mut open)
                .show(ctx, |ui| {
                    crate::ui::reading_style(ui);
                    let mut cx = Ctx::new(&path, &snapshot, idle, &mut requests);
                    cx.checks = checks.clone();
                    cx.ignore_whitespace = request.ignore_whitespace;
                    cx.image_diff_mode = image_mode;
                    cx.diff_context = request.context;
                    cx.external = external.clone();
                    cx.editor_unsaved = editor_unsaved;
                    cx.snapshot_keep_days = keep_days;
                    tool.ui(ui, &mut cx);
                });
            crate::tools::widgets::name_window_title(ctx, window_id, &title);
            if tool.wants_close() || (!open && !tool.has_unsaved_changes()) {
                closed.push(index);
            } else if !open {
                blocked_close = true;
            }
        }
        for index in closed.into_iter().rev() {
            self.tools.remove(index);
        }
        if blocked_close {
            self.notify(tr("Save or discard your edits before closing the editor."), true);
        }
        for request in requests {
            self.handle(request);
        }
    }

    pub fn handle(&mut self, request: Request) {
        match request {
            Request::Act { label, action } => self.act(&label, action),
            Request::ActWithRecord { label, action } => self.act_with_record(&label, action),
            Request::ActRecording { label, title, detail, mode, action } => {
                self.act_recording_mode_detail(&label, &title, detail, mode, action)
            }
            Request::RecordUndo { title, detail, step } => {
                if let Some(repo) = self.repo_mut() {
                    repo.record_step(HistoryEntry { title, detail, step });
                }
            }
            Request::Notice { text, is_error } => self.notify(text, is_error),
            Request::SelectCommit(hash) => self.select_commit(hash),
            Request::OpenRepository(path) => self.open(path),
            Request::Open(tool) => self.open_tool(tool),
            Request::Dialog(dialog) => self.dialog = Some(*dialog),
            Request::OpenMergeTool(path) => {
                let context = self.worker.context.clone();
                self.open_in_merge_tool(&path, &context);
            }
            Request::CheckOut(request) => self.check_out_from_launchpad(request),
            Request::ReviewAgent { task, base, head } => self.review_agent(task, base, head),
            Request::LaunchAgent { worktree, program, args } => {
                let context = self.worker.context.clone();
                self.launch_agent(&context, worktree, &program, &args);
            }
            Request::Merge(branch) => self.request_merge(branch),
            Request::CreatePullRequest(name) => self.create_pull_request_for(&name),
            Request::Refresh => self.load(true),
            Request::SetImageDiffMode(mode) => self.settings.image_diff_mode = mode,
        }
    }

    fn finish_clone(&mut self) {
        let Some(task) = self.pending_clone.as_mut() else { return };
        let Some(result) = task.get() else { return };
        let result = result.clone();
        self.pending_clone = None;
        self.busy = None;
        match result {
            Ok(path) => {
                // The first clone's parent folder becomes the default; an explicit choice stays.
                if self.settings.clone_folder.is_none() {
                    self.settings.clone_folder = path.parent().map(Path::to_path_buf);
                }
                let folder = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                self.notify_finished(FinishedWork::Clone(Ok(folder)));
                self.notify(tr_fmt!("Cloned into {path}.", path = path.display()), false);
                self.open(path);
            }
            Err(error) => {
                self.notify_finished(FinishedWork::Clone(Err(error.to_string())));
                self.notify(tr_fmt!("Clone failed: {error}", error = error), true);
            }
        }
    }

    /// Starts reading which local tags `remote` lacks. The push confirmation opens when the read
    /// finishes, for the repository that was active when it started.
    pub fn scan_tags_for_remote(&mut self, remote: String, addresses: std::collections::BTreeMap<String, Vec<String>>) {
        if self.busy.is_some() || self.pending_tag_scan.is_some() {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        let path = repo.path.clone();
        let expected = addresses.get(&remote).cloned().unwrap_or_default();
        self.busy = Some(tr("Read tags").into());
        let context = self.worker.context.clone();
        let (read_path, read_remote) = (path.clone(), remote.clone());
        let task = Task::spawn(&context, move || GitClient::new().tags_missing_on_remote(&read_remote, &expected, &read_path));
        self.pending_tag_scan = Some(TagScan { path, remote, addresses, task });
    }

    /// Opens the push confirmation once the tags have been read, or reports that there is
    /// nothing to push. A read for a repository that is no longer active is dropped.
    fn finish_tag_scan(&mut self) {
        let Some(scan) = self.pending_tag_scan.as_mut() else { return };
        let Some(result) = scan.task.get().cloned() else { return };
        let Some(scan) = self.pending_tag_scan.take() else { return };
        self.busy = None;
        if self.repos.get(self.active).is_none_or(|repo| repo.path != scan.path) {
            return;
        }
        match result {
            Err(error) => self.notify(tr_fmt!("Could not read the tags on {remote}: {error}", remote = scan.remote, error = error), true),
            Ok(tags) if tags.missing.is_empty() => {
                let text = if tags.conflicting.is_empty() {
                    tr_fmt!("Every local tag is already on {remote}.", remote = scan.remote)
                } else {
                    tr_fmt!(
                        "No local tags are missing from {remote}. {count} differ there and were not pushed.",
                        remote = scan.remote,
                        count = tags.conflicting.len()
                    )
                };
                self.notify(text, false);
            }
            Ok(tags) => {
                let (title, message) = crate::ui::dialogs::push_tags_confirmation(&scan.remote, &tags.missing, &tags.conflicting);
                let pending = Pending::PushTags { remote: scan.remote, tags: tags.missing, addresses: scan.addresses };
                self.confirm(title, message, tr("Push tags"), pending);
            }
        }
    }

    /// Opens the confirmation for pushing every local branch to `remote`. The branches, with the
    /// commit each points to, and the remote's push addresses are those shown now, so the push
    /// refuses if any of them has changed by the time it is confirmed. Detached HEAD is not a branch.
    pub fn open_push_branches(&mut self, remote: String) {
        if !self.idle() {
            return;
        }
        let Some(snapshot) = self.snapshot() else { return };
        let branches: Vec<(String, String)> = snapshot
            .branches
            .iter()
            .filter(|branch| !branch.is_remote && !branch.is_detached())
            .map(|b| (b.name.clone(), b.tip.clone()))
            .collect();
        let addresses = snapshot.remote_push_addresses.get(&remote).cloned().unwrap_or_default();
        if branches.is_empty() {
            self.notify(tr("There are no local branches to push."), true);
            return;
        }
        let (title, message) = crate::ui::dialogs::push_branches_confirmation(&remote, &branches);
        self.confirm(title, message, tr("Push branches"), Pending::PushBranches { remote, branches, addresses });
    }

    // MARK: Refresh

    /// Watches the active repository for changes made in other apps, and its Git directory too
    /// when that lies outside the folder, as a linked worktree's does.
    fn watch_active(&mut self) {
        use notify::Watcher;
        let Some(repo) = self.repo() else { return };
        let path = repo.path.clone();
        let git_dir = repo.snapshot.as_ref().and_then(|snapshot| snapshot.absolute_git_dir.clone());
        if !self.settings.auto_refresh {
            self.watcher = None;
            return;
        }
        let extra = git_dir.map(|dir| extra_watch_paths(&path, &dir)).unwrap_or_default();
        let extra_paths: Vec<PathBuf> = extra.iter().map(|(dir, _)| dir.clone()).collect();
        if self.watcher.as_ref().is_some_and(|watch| watch.path == path && watch.extra == extra_paths) {
            return;
        }
        let (sender, events) = std::sync::mpsc::channel();
        let context = self.worker.context.clone();
        let watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
            context.request_repaint_after(WATCH_DEBOUNCE);
        });
        self.watcher = None;
        if let Ok(mut watcher) = watcher {
            if watcher.watch(&path, notify::RecursiveMode::Recursive).is_ok() {
                // A path that cannot be watched is left out; the folder's own watch still counts.
                for (dir, mode) in &extra {
                    let _ = watcher.watch(dir, *mode);
                }
                let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let mut shared = Vec::new();
                for (dir, mode) in &extra {
                    if matches!(mode, notify::RecursiveMode::NonRecursive) {
                        shared.push(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone()));
                        shared.push(dir.clone());
                    }
                }
                self.watcher = Some(Watch { path, canonical, extra: extra_paths, shared, _watcher: watcher, events });
            }
        }
    }

    fn auto_refresh(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.was_focused {
            self.activation_refresh = true;
        }
        self.was_focused = focused;
        if let Some(watch) = &self.watcher {
            // NiceGit's own actions refresh as they finish; skip changes from before then.
            let last_load = self.repo().map(|r| r.last_load).unwrap_or_else(Instant::now);
            while let Ok(event) = watch.events.try_recv() {
                let Ok(event) = event else { continue };
                if changes_visible_state(&event) && !only_other_shared_files(&event, &watch.shared) && last_load.elapsed() > WATCH_DEBOUNCE
                {
                    self.watched_change.get_or_insert_with(Instant::now);
                    if let Some(repo) = self.repos.get_mut(self.active) {
                        repo.snapshot_changed_at = Some(Instant::now());
                    }
                    if touches_git_directory(&event, &watch.path, &watch.canonical) {
                        self.watched_git_change = true;
                    }
                }
            }
        }
        // As in the Mac app, nothing refreshes under an action, a dialog, or a window the user is
        // reviewing.
        let quiet = self.busy.is_none()
            && self.dialog.is_none()
            && !self.tools.iter().any(|tool| tool.holds_refresh())
            && self.repo().is_some_and(|r| !r.loading && r.snapshot.is_some());
        if !quiet {
            return;
        }
        // Returning to the app always refreshes, as in the Mac app; the setting covers changes
        // noticed while NiceGit is in use.
        // A snapshot read moments ago is current: the window gaining focus as it first opens, or
        // straight after a load, needs no second read.
        let regained =
            std::mem::take(&mut self.activation_refresh) && self.repo().is_some_and(|r| r.last_load.elapsed() >= Duration::from_secs(1));
        let auto = self.settings.auto_refresh;
        let watched = auto && self.watched_change.is_some_and(|at| at.elapsed() >= WATCH_DEBOUNCE);
        let periodic = auto && focused && self.repo().is_some_and(|r| r.last_load.elapsed() >= AUTO_REFRESH);
        if regained || watched || periodic {
            // Only a watched working file changed, and nothing in the Git directory did, so the
            // branches, commits, and other refs are as the snapshot has them. Any other trigger
            // reads everything.
            let quick = watched && !regained && !periodic && !self.watched_git_change;
            self.watched_change = None;
            if quick {
                self.load_quick();
            } else {
                self.load(false);
            }
        }
        if focused {
            ctx.request_repaint_after(AUTO_REFRESH);
        }
    }

    /// On first launch the window may be larger than a small screen; shrink it to fit.
    fn fit_to_monitor(&mut self, ctx: &egui::Context) {
        if self.fitted_to_monitor {
            return;
        }
        let (monitor, inner) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().inner_rect));
        let (Some(monitor), Some(inner)) = (monitor, inner) else { return };
        self.fitted_to_monitor = true;
        let fits = egui::vec2(monitor.x - 40.0, monitor.y - 80.0);
        if inner.width() > fits.x || inner.height() > fits.y {
            let size = inner.size().min(fits).max(egui::vec2(900.0, 560.0));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(20.0, 20.0)));
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let appearance = if self.preview_light { theme::Appearance::Light } else { self.settings.appearance };
        let dark_theme = if self.settings.use_dark_theme { self.settings.dark_color_theme } else { self.settings.color_theme };
        let wanted = (appearance, self.settings.graph_palette, self.settings.color_theme, dark_theme);
        theme::note_showing_dark(ctx.theme() == egui::Theme::Dark);
        if self.applied_appearance != Some(wanted) {
            // A change of theme fades in from the old theme's colour, unless motion is reduced;
            // the first theme of the session just appears.
            if self.applied_appearance.is_some() && !self.settings.reduce_motion {
                let old = ctx.style_of(ctx.theme()).visuals.panel_fill;
                self.theme_fade = Some((old, ctx.input(|i| i.time)));
            }
            // The colour themes are set first, so the visuals are built from them.
            theme::set_color_themes(wanted.2, wanted.3);
            theme::apply(ctx, wanted.0);
            theme::set_graph_palette(wanted.1);
            self.applied_appearance = Some(wanted);
        }
        crate::syntax::set_enabled(self.settings.syntax_highlighting);
        self.paint_theme_fade(ctx);
    }

    /// Paints the old theme's colour over the window, fading out, after the theme changes.
    fn paint_theme_fade(&mut self, ctx: &egui::Context) {
        const FADE_SECONDS: f64 = 0.28;
        let Some((color, start)) = self.theme_fade else { return };
        let t = (ctx.input(|i| i.time) - start) / FADE_SECONDS;
        if !(0.0..1.0).contains(&t) {
            self.theme_fade = None;
            return;
        }
        // Ease out, so the new theme settles in gently.
        let remaining = (1.0 - t as f32).powi(2);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("theme fade")));
        painter.rect_filled(ctx.content_rect(), 0.0, color.gamma_multiply(remaining * 0.85));
        ctx.request_repaint();
    }

    /// The running bisect, once its status has been read after the last refresh.
    pub fn bisect_status(&self) -> Option<nicegit_core::bisect::BisectStatus> {
        let task = self.repos.get(self.active)?.bisect.as_ref()?;
        task.peek().cloned().flatten()
    }

    /// Whether the branch tip is in the loaded history of the current checkout.
    pub fn branch_is_merged(branch: &Branch, snapshot: &Snapshot) -> bool {
        let Some(head) = snapshot.head_hash.as_deref() else { return false };
        commit_reaches(&snapshot.commits, head, &branch.tip)
    }
}

/// Whether `target` can be reached from `from` by following parents through `commits`.
pub(crate) fn commit_reaches(commits: &[nicegit_core::Commit], from: &str, target: &str) -> bool {
    let by_hash: std::collections::HashMap<&str, &nicegit_core::Commit> = commits.iter().map(|c| (c.hash.as_str(), c)).collect();
    let mut stack = vec![from];
    let mut seen = std::collections::HashSet::new();
    while let Some(hash) = stack.pop() {
        if hash == target {
            return true;
        }
        if !seen.insert(hash) {
            continue;
        }
        if let Some(commit) = by_hash.get(hash) {
            stack.extend(commit.parents.iter().map(String::as_str));
        }
    }
    false
}

/// Windows' canonical paths start with `\\?\`, which Git and users do not expect.
/// The entry at `path` in the listing of commit `hash`, once that listing has arrived.
fn listed_entry(repo: &mut Repo, hash: &str, path: &str) -> Option<nicegit_core::commit_tree::TreeEntry> {
    let tree = repo.commit_tree.as_mut().filter(|tree| tree.hash == hash)?;
    let listing = tree.listing.get()?.as_ref().ok()?;
    listing.entries.iter().find(|entry| entry.path == path).cloned()
}

pub(crate) fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Starts reading a system font for the locale's characters on a background thread, when the
/// locale needs one. Tests never read fonts from the machine.
fn start_font_load(locale: Locale) -> Option<Receiver<(Locale, Option<Vec<u8>>)>> {
    if !locale.needs_cjk_font() || cfg!(test) {
        return None;
    }
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        // The app may have closed by the time the font is read; then nobody needs it.
        let _ = sender.send((locale, crate::i18n::load_cjk_font(locale)));
    });
    Some(receiver)
}

impl NiceGitApp {
    /// Changes the interface language at once, and starts reading a font if the new language
    /// needs one.
    pub fn set_language(&mut self, ctx: &egui::Context, language: crate::settings::Language) {
        self.settings.language = language;
        let locale = language.resolve();
        crate::i18n::set_locale(locale);
        self.font_load = start_font_load(locale);
        ctx.request_repaint();
    }

    /// Adds the font for the language's characters once it has been read, and says so when the
    /// machine has none.
    fn receive_language_font(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.font_load else { return };
        let Ok((locale, bytes)) = receiver.try_recv() else { return };
        self.font_load = None;
        match bytes {
            Some(bytes) => crate::i18n::install_cjk_font(ctx, locale, bytes),
            None if !self.font_notice_shown => {
                self.font_notice_shown = true;
                let text = match locale {
                    Locale::Japanese => crate::i18n::tr("No Japanese font was found; some text may not display."),
                    _ => crate::i18n::tr("No Chinese font was found; some text may not display."),
                };
                self.notice = Some(Notice { text: text.into(), is_error: false, action: None, detail: None });
            }
            None => {}
        }
    }
}

impl eframe::App for NiceGitApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let first = ctx.cumulative_pass_nr() == 0;
        if first {
            crate::timing::report("first frame: started", crate::timing::since_start());
        }
        self.apply_theme(&ctx);
        self.keep_zoom(&ctx);
        self.fit_to_monitor(&ctx);
        self.receive();
        // Tabs closed or reordered since the last frame change which folders use the profile.
        self.sync_profile_identity();
        self.receive_language_font(&ctx);
        self.receive_trust_checks();
        self.read_other_tabs();
        self.poll_merge_tool();
        self.receive_templates();
        self.receive_signing_setups();
        self.receive_stack_reads();
        self.receive_worktree_reads();
        self.refresh_worktree_summaries(&ctx);
        self.receive_repository_shapes();
        self.receive_identities();
        self.receive_message_copies(&ctx);
        self.finish_clone();
        self.finish_update_check();
        self.finish_draft();
        self.finish_install(&ctx);
        if self.uses_sparkle() {
            self.sync_sparkle(false);
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        } else {
            self.poll_delivery(&ctx);
        }
        self.finish_tag_scan();
        self.finish_cherry_pick_review();
        self.finish_cherry_pick_after_checkout();
        self.text_menu_events(&ctx);
        self.shortcuts(&ctx);
        self.drop_folders(&ctx);
        self.auto_refresh(&ctx);
        self.auto_fetch(&ctx);
        self.auto_snapshot(&ctx);
        self.auto_pr_status(&ctx);
        self.auto_open_requests(&ctx);
        self.debug_open(&ctx);
        if first {
            crate::timing::report("first frame: before layout", crate::timing::since_start());
        }
        self.layout(ui);
        if first {
            crate::timing::report("first frame: after layout", crate::timing::since_start());
        }
        // Drawn after the window so the tour's marks and the welcome pages paint on top.
        self.onboarding_ui(&ctx);
        self.finish_pending_check_out();
        self.mission_ui(&ctx);
        self.tool_windows(&ctx);
        self.dialogs(&ctx);
        self.pull_request_window(&ctx);
        self.palette_window(&ctx);
        self.go_to_file_window(&ctx);
        self.update_window(&ctx);
        self.whats_new_window(&ctx);
        self.settings_window(&ctx);
        self.workspaces_window(&ctx);
        self.profiles_window(&ctx);
        self.shortcuts_window(&ctx);
        self.text_menu(&ctx);
        crate::theme::keyboard_focus_ring(&ctx);
        let shown = self.repo().is_some_and(|repo| repo.snapshot.is_some());
        self.timings.frame(self.active, shown);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // eframe has saved preferences and drafts, and the quit is no longer cancellable.
        if self.uses_sparkle() {
            self.finish_sparkle();
            return;
        }
        if let Err(reason) = self.install_on_quit() {
            eprintln!("NiceGit update: {reason}");
            #[cfg(not(test))]
            let _ = notify_rust::Notification::new().summary("NiceGit").body(&reason).show();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.save_draft();
        self.settings.open = self.repos.iter().map(|r| r.path.clone()).collect();
        self.settings.active = self.active;
        self.keep_tabs_in_profile();
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
        #[cfg(not(test))]
        {
            let hint = self.repos.get(self.active).map(|repo| crate::preload::Key {
                path: repo.path.clone(),
                limit: PAGE,
                scope: self.settings.history_scope,
                hidden: self.settings.hidden_branches_of(&repo.path),
                solo: self.settings.solo_branch_of(&repo.path),
                identity: self.active_profile().and_then(crate::settings::Profile::identity).map(|i| (i.name, i.email, i.signing_key)),
            });
            crate::preload::save_hint(hint.as_ref());
        }
    }
}

/// The paths outside the watched folder whose changes change the checkout: its Git directory, and
/// for a linked worktree, whose `commondir` file names the shared Git directory, that directory's
/// refs and `packed-refs`. A Git directory inside the folder is already watched, so nothing is
/// returned for it. The shared directory is not watched recursively: other worktrees write their
/// indexes and objects there. Only file system checks are made; no Git process runs.
fn extra_watch_paths(root: &Path, git_dir: &Path) -> Vec<(PathBuf, notify::RecursiveMode)> {
    use notify::RecursiveMode::{NonRecursive, Recursive};
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    // The file system may report either spelling, so a directory inside the folder in either
    // counts as inside it.
    let inside_root = |dir: &Path| {
        let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        [dir, resolved.as_path()].iter().any(|dir| dir.starts_with(root) || dir.starts_with(&canonical_root))
    };
    let mut paths = Vec::new();
    if inside_root(git_dir) || !git_dir.is_dir() {
        return paths;
    }
    paths.push((git_dir.to_path_buf(), Recursive));
    let Ok(text) = std::fs::read_to_string(git_dir.join("commondir")) else { return paths };
    // Only Git's own line terminator goes; a path may end in spaces.
    let text = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(&text);
    let common = normalized(&git_dir.join(text));
    if inside_root(&common) || !common.is_dir() {
        return paths;
    }
    let refs = common.join("refs");
    if refs.is_dir() {
        paths.push((refs, Recursive));
    }
    paths.push((common, NonRecursive));
    paths
}

/// `path` with its `.` and `..` components resolved as text, so `<git dir>/../..` names the
/// directory two levels up. Symbolic links are not resolved.
fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if out.pop() => {}
            other => out.push(other),
        }
    }
    out
}

/// Whether a file system event can change what NiceGit shows. Reading a file is not a change:
/// on Linux every open is reported, and reacting to the reads of NiceGit's own refresh would
/// refresh again in a loop. Object writes and lock files come with every Git command; the
/// index, refs, and working files are what change the visible state.
fn changes_visible_state(event: &notify::Event) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    let changed = match event.kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    };
    changed
        && event.paths.iter().any(|path| {
            let text = path.to_string_lossy().replace('\\', "/");
            !text.contains("/.git/objects/")
                && !text.contains("/.git/logs/")
                // NiceGit's own snapshots write these refs, which must not refresh the view.
                && !text.contains("/refs/nicegit/")
                && !is_worktree_reflog(path)
                && !text.ends_with(".lock")
                && !text.contains("/target/")
        })
}

/// Whether every path of an event is a file directly in a linked worktree's shared Git directory
/// other than `packed-refs` and `HEAD`: the main checkout's index and configuration change there
/// without changing this checkout.
fn only_other_shared_files(event: &notify::Event, shared: &[PathBuf]) -> bool {
    !shared.is_empty()
        && event.paths.iter().all(|path| {
            path.parent().is_some_and(|parent| shared.iter().any(|dir| dir == parent))
                && !path.file_name().is_some_and(|name| name == "packed-refs" || name == "HEAD")
        })
}

/// Whether a path is a reflog of a linked worktree, `<common>/.git/worktrees/<name>/logs/...`.
/// Git appends to it with every commit, switch, and reset; the refs and HEAD it records are
/// watched themselves. The `.git` component keeps a working file named `logs` from matching.
fn is_worktree_reflog(path: &Path) -> bool {
    let parts: Vec<_> = path.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    parts.windows(4).any(|part| part[0] == ".git" && part[1] == "worktrees" && part[3] == "logs")
}

/// Whether a watched path is in a Git directory: `.git` itself or anything under it. A linked
/// worktree keeps its Git directory elsewhere, so a path outside the watched folder counts too.
/// Either spelling of the root is accepted, since the file system may report a resolved path.
fn touches_git_directory(event: &notify::Event, root: &Path, canonical: &Path) -> bool {
    event.paths.iter().any(|path| {
        let text = path.to_string_lossy().replace('\\', "/");
        text.contains("/.git/") || text.ends_with("/.git") || !(path.starts_with(root) || path.starts_with(canonical))
    })
}

#[cfg(test)]
mod tracking_key_tests {
    use nicegit_core::{Branch, Snapshot};

    use super::tracking_key;

    fn local(name: &str, tip: &str, upstream: Option<&str>) -> Branch {
        Branch {
            name: name.into(),
            is_current: false,
            is_remote: false,
            tip: tip.into(),
            subject: String::new(),
            upstream: upstream.map(str::to_string),
        }
    }

    /// A remote-tracking branch, named as `git branch --all` lists it.
    fn remote(name: &str, tip: &str) -> Branch {
        Branch {
            name: format!("remotes/{name}"),
            is_current: false,
            is_remote: true,
            tip: tip.into(),
            subject: String::new(),
            upstream: None,
        }
    }

    fn tracked() -> Snapshot {
        Snapshot {
            branches: vec![
                local("main", "a1", Some("refs/remotes/origin/main")),
                local("topic", "b1", Some("refs/remotes/origin/topic")),
                remote("origin/main", "a1"),
                remote("origin/topic", "b2"),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn the_same_tips_give_equal_keys() {
        assert_eq!(tracking_key(&tracked()), tracking_key(&tracked()));
        assert_eq!(tracking_key(&tracked()).len(), 2);
    }

    #[test]
    fn a_moved_local_tip_changes_the_key() {
        let mut moved = tracked();
        moved.branches[1].tip = "b3".into();
        assert_ne!(tracking_key(&moved), tracking_key(&tracked()));
    }

    #[test]
    fn a_moved_upstream_tip_changes_the_key() {
        let mut moved = tracked();
        moved.branches[3].tip = "b3".into();
        assert_ne!(tracking_key(&moved), tracking_key(&tracked()));
    }

    #[test]
    fn a_removed_upstream_ref_changes_the_key_to_none() {
        let mut gone = tracked();
        gone.branches.remove(3);
        let key = tracking_key(&gone);
        assert_eq!(
            key,
            vec![
                ("main".to_string(), "a1".to_string(), "refs/remotes/origin/main".to_string(), Some("a1".to_string())),
                ("topic".to_string(), "b1".to_string(), "refs/remotes/origin/topic".to_string(), None),
            ]
        );
        assert_ne!(key, tracking_key(&tracked()));
    }

    #[test]
    fn removing_an_upstream_setting_changes_the_key() {
        let mut unset = tracked();
        unset.branches[1].upstream = None;
        assert_ne!(tracking_key(&unset), tracking_key(&tracked()));
    }

    #[test]
    fn branches_without_an_upstream_do_not_affect_the_key() {
        let mut others = tracked();
        others.branches.push(local("scratch", "c1", None));
        others.branches.push(remote("origin/scratch", "c1"));
        let before = tracking_key(&tracked());
        assert_eq!(tracking_key(&others), before);
        others.branches[4].tip = "c2".into();
        assert_eq!(tracking_key(&others), before);
        others.branches[5].tip = "c3".into();
        assert_eq!(tracking_key(&others), before);
    }
}

#[cfg(test)]
mod lease_tests {
    use super::lease_was_refused;

    #[test]
    fn a_moved_remote_branch_refuses_the_lease_and_a_plain_refusal_does_not() {
        let stale = " ! [rejected]        main -> main (stale info)\nerror: failed to push some refs to 'origin'";
        assert!(lease_was_refused(stale));
        assert!(!lease_was_refused(" ! [remote rejected] main -> main (pre-receive hook declined)"));
        assert!(!lease_was_refused("fatal: unable to access 'https://x.invalid/': Could not resolve host"));
        assert!(!lease_was_refused("Git could not run `force push`: Set an upstream branch before force pushing."));
    }
}

#[cfg(test)]
mod pull_needs_integration_tests {
    use super::pull_needs_integration;

    #[test]
    fn a_diverged_branch_refused_by_fast_forward_needs_a_merge_or_rebase() {
        assert!(pull_needs_integration("fatal: Not possible to fast-forward, aborting."));
        assert!(pull_needs_integration("fatal: Not possible to fast forward, aborting."));
        assert!(!pull_needs_integration("fatal: unable to access 'https://x.invalid/': Could not resolve host"));
        assert!(!pull_needs_integration("error: Your local changes to the following files would be overwritten by merge"));
    }
}

#[cfg(test)]
mod naming_problem_tests {
    use super::naming_problem;

    #[test]
    fn everyday_naming_mistakes_read_plainly() {
        let says = |error: &str, words: &str| naming_problem(error).is_some_and(|plain| plain.contains(words));
        assert!(says("fatal: 'my branch' is not a valid branch name", "cannot be used"));
        assert!(says("fatal: a branch named 'topic' already exists", "branch with that name"));
        assert!(says("fatal: tag 'v1.0' already exists", "tag with that name"));
        assert!(says("fatal: destination path 'app' already exists and is not an empty directory.", "already has files"));
        assert!(says(" ! [rejected]        v1.0       -> v1.0  (would clobber existing tag)", "would not replace"));
        assert_eq!(naming_problem("fatal: not a git repository"), None);
    }
}

#[cfg(test)]
mod remote_problem_tests {
    use super::remote_problem;

    #[test]
    fn common_remote_failures_read_plainly_and_others_are_left_alone() {
        let says = |error: &str, words: &str| remote_problem(error).is_some_and(|plain| plain.contains(words));
        assert!(says("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.", "SSH key"));
        assert!(says("fatal: Authentication failed for 'https://github.com/a/b.git/'", "sign-in"));
        assert!(says("fatal: could not read Username for 'https://github.com': terminal prompts disabled", "sign-in"));
        assert!(says("fatal: unable to access 'https://x.invalid/': Could not resolve host: x.invalid", "could not be reached"));
        assert!(says("remote: Repository not found.\nfatal: repository 'https://github.com/a/b.git/' not found", "not found"));
        assert_eq!(remote_problem("error: failed to push some refs to 'origin'\nhint: Updates were rejected"), None);
        assert_eq!(remote_problem("fatal: bad object 4038f00d"), None, "a hash containing 403 is not a sign-in failure");
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, EventKind, ModifyKind};
    use notify::Event;

    use std::path::Path;

    use super::{changes_visible_state, only_other_shared_files, touches_git_directory};

    fn event(kind: EventKind, path: &str) -> Event {
        Event::new(kind).add_path(path.into())
    }

    #[test]
    fn git_directory_changes_are_told_apart_from_working_files() {
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        let root = Path::new("/repo");
        let touches = |path: &str| touches_git_directory(&event(write, path), root, root);
        assert!(touches("/repo/.git/refs/heads/main"));
        assert!(touches("/repo/.git/index"));
        assert!(touches("/repo/.git"), "a linked worktree's .git file");
        assert!(touches("/elsewhere/git-dir/HEAD"), "a path outside the watched folder");
        assert!(!touches("/repo/src/main.rs"));
        assert!(!touches("/repo/.gitignore"));
        assert!(!touches("/repo/notes/.git-notes.txt"));
    }

    #[test]
    fn reads_never_trigger_a_refresh_but_writes_do() {
        let file = "/repo/src/main.rs";
        assert!(!changes_visible_state(&event(EventKind::Access(AccessKind::Open(AccessMode::Any)), file)));
        assert!(!changes_visible_state(&event(EventKind::Access(AccessKind::Close(AccessMode::Read)), file)));
        assert!(changes_visible_state(&event(EventKind::Access(AccessKind::Close(AccessMode::Write)), file)));
        assert!(changes_visible_state(&event(EventKind::Modify(ModifyKind::Data(DataChange::Content)), file)));
        assert!(changes_visible_state(&event(EventKind::Create(CreateKind::File), "/repo/.git/index")));
    }

    #[test]
    fn git_internals_that_change_with_every_command_are_ignored() {
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        for path in ["/repo/.git/objects/ab/cdef", "/repo/.git/logs/HEAD", "/repo/.git/index.lock", "/repo/target/debug/app"] {
            assert!(!changes_visible_state(&event(write, path)), "{path}");
        }
        assert!(changes_visible_state(&event(write, "/repo/.git/refs/heads/main")));
    }

    #[test]
    fn a_linked_worktrees_reflog_is_ignored_but_its_head_is_not() {
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        let linked = "/main/.git/worktrees/feature";
        assert!(!changes_visible_state(&event(write, &format!("{linked}/logs/HEAD"))));
        assert!(changes_visible_state(&event(write, &format!("{linked}/HEAD"))));
        assert!(changes_visible_state(&event(write, &format!("{linked}/index"))));
        // A working file named like the reflog is still a change.
        assert!(changes_visible_state(&event(write, "/repo/worktrees/feature/logs/notes.txt")));
        assert!(changes_visible_state(&event(write, "/repo/logs/worktrees/x/y")));
    }

    #[test]
    fn only_packed_refs_and_head_count_in_a_shared_git_directory() {
        use std::path::PathBuf;
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        let shared = [PathBuf::from("/main/.git")];
        assert!(only_other_shared_files(&event(write, "/main/.git/index"), &shared));
        assert!(only_other_shared_files(&event(write, "/main/.git/config"), &shared));
        assert!(!only_other_shared_files(&event(write, "/main/.git/packed-refs"), &shared));
        assert!(!only_other_shared_files(&event(write, "/main/.git/HEAD"), &shared));
        // Refs and the worktree's own Git directory are below it, not directly in it.
        assert!(!only_other_shared_files(&event(write, "/main/.git/refs/heads/main"), &shared));
        assert!(!only_other_shared_files(&event(write, "/main/.git/worktrees/linked/HEAD"), &shared));
        // Without a shared directory nothing is set aside.
        assert!(!only_other_shared_files(&event(write, "/main/.git/index"), &[]));
    }
}

#[cfg(test)]
mod watch_path_tests {
    use std::path::PathBuf;

    use notify::RecursiveMode;

    use super::extra_watch_paths;
    use crate::ui_tests::{git, repository, temp_dir};

    /// The paths and whether each is watched recursively, with paths made canonical so that
    /// the `/var` and `/private/var` spellings of a temporary folder compare equal.
    fn canonical(paths: &[(PathBuf, RecursiveMode)]) -> Vec<(PathBuf, bool)> {
        paths
            .iter()
            .map(|(path, mode)| {
                let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                (path, matches!(mode, RecursiveMode::Recursive))
            })
            .collect()
    }

    #[test]
    fn an_ordinary_repository_adds_no_paths() {
        let repo = repository();
        assert!(extra_watch_paths(repo.path(), &repo.path().join(".git")).is_empty());
    }

    #[test]
    fn a_linked_worktree_watches_its_git_directory_and_the_shared_refs() {
        let repo = repository();
        let folder = temp_dir();
        let worktree = folder.path().join("linked");
        git(repo.path(), &["worktree", "add", "-q", worktree.to_str().unwrap(), "-b", "linked"]);
        let git_dir = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]));
        let common = repo.path().join(".git");

        let paths = extra_watch_paths(&worktree, &git_dir);
        assert_eq!(
            canonical(&paths),
            canonical(&[
                (git_dir.clone(), RecursiveMode::Recursive),
                (common.join("refs"), RecursiveMode::Recursive),
                (common.clone(), RecursiveMode::NonRecursive),
            ])
        );
    }

    #[test]
    fn a_commondir_may_be_absolute_and_end_in_crlf() {
        let folder = temp_dir();
        let root = folder.path().join("root");
        let git_dir = folder.path().join("gitdir");
        let common = folder.path().join("common");
        for dir in [&root, &git_dir, &common.join("refs")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(git_dir.join("commondir"), format!("{}\r\n", common.display())).unwrap();

        assert_eq!(
            extra_watch_paths(&root, &git_dir),
            vec![
                (git_dir.clone(), RecursiveMode::Recursive),
                (common.join("refs"), RecursiveMode::Recursive),
                (common.clone(), RecursiveMode::NonRecursive),
            ]
        );
    }

    #[test]
    fn a_relative_commondir_is_read_from_the_git_directory_and_stripped_of_one_newline_only() {
        let folder = temp_dir();
        let root = folder.path().join("root");
        let git_dir = folder.path().join("main").join(".git").join("worktrees").join("linked");
        let common = folder.path().join("main").join(".git");
        for dir in [&root, &git_dir, &common.join("refs")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();

        let paths = extra_watch_paths(&root, &git_dir);
        assert_eq!(paths[1], (common.join("refs"), RecursiveMode::Recursive));
        assert_eq!(paths[2], (common.clone(), RecursiveMode::NonRecursive));
        // A name that ends in a space keeps it; only the line terminator is removed. That
        // directory does not exist, so only the Git directory itself is returned. Windows drops
        // a trailing space from a name, so there the path would name the shared directory.
        if cfg!(not(windows)) {
            std::fs::write(git_dir.join("commondir"), "../.. \n").unwrap();
            assert_eq!(extra_watch_paths(&root, &git_dir).len(), 1);
        }
    }

    #[test]
    fn a_git_directory_inside_the_folder_adds_nothing() {
        let folder = temp_dir();
        let root = folder.path().join("root");
        let git_dir = root.join(".git").join("worktrees").join("linked");
        std::fs::create_dir_all(root.join(".git").join("refs")).unwrap();
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
        // The folder's own watch covers it.
        assert!(extra_watch_paths(&root, &git_dir).is_empty());
    }
}

#[cfg(test)]
mod history_tests {
    use std::path::PathBuf;

    use nicegit_core::undo::{UndoMode, UndoStep};

    use super::{HistoryEntry, Repo, MAX_UNDO_STEPS};

    fn step(title: &str) -> HistoryEntry {
        let step = UndoStep::BranchMove { branch: "main".into(), before: "a".into(), after: "b".into(), mode: UndoMode::Soft };
        HistoryEntry { title: title.into(), detail: None, step }
    }

    fn titles(stack: &[HistoryEntry]) -> Vec<&str> {
        stack.iter().map(|entry| entry.title.as_str()).collect()
    }

    #[test]
    fn undo_steps_past_the_cap_drop_the_oldest() {
        let mut repo = Repo::new(PathBuf::new());
        for n in 0..MAX_UNDO_STEPS + 5 {
            repo.record_step(step(&format!("Step {n}")));
        }
        assert_eq!(repo.undo.len(), 20);
        assert_eq!(repo.undo.first().map(|e| e.title.as_str()), Some("Step 5"));
        assert_eq!(repo.undo.last().map(|e| e.title.as_str()), Some("Step 24"));
    }

    #[test]
    fn history_new_action_clears_redo_steps() {
        let mut repo = Repo::new(PathBuf::new());
        repo.record_step(step("A"));
        repo.record_step(step("B"));
        let undone = repo.pop_undo().expect("B");
        repo.push_redo(undone);
        assert_eq!(titles(&repo.redo), ["B"]);

        repo.record_step(step("C"));
        assert!(repo.redo.is_empty(), "a new action ends the redo chain");
        assert_eq!(titles(&repo.undo), ["A", "C"]);
    }

    #[test]
    fn history_undo_then_redo_then_undo_again() {
        let mut repo = Repo::new(PathBuf::new());
        repo.record_step(step("A"));
        repo.record_step(step("B"));

        let undone = repo.pop_undo().expect("B");
        repo.push_redo(undone);
        assert_eq!(titles(&repo.undo), ["A"]);

        let redone = repo.pop_redo().expect("B again");
        repo.push_undo_keep_redo(redone);
        assert_eq!(titles(&repo.undo), ["A", "B"]);
        assert!(repo.redo.is_empty());

        let undone = repo.pop_undo().expect("B once more");
        repo.push_redo(undone);
        assert_eq!(titles(&repo.undo), ["A"]);
        assert_eq!(titles(&repo.redo), ["B"]);
    }

    #[test]
    fn history_redo_keeps_the_remaining_redo_steps() {
        let mut repo = Repo::new(PathBuf::new());
        for title in ["A", "B", "C"] {
            repo.record_step(step(title));
        }
        for _ in 0..3 {
            let undone = repo.pop_undo().expect("a step to undo");
            repo.push_redo(undone);
        }
        assert!(repo.undo.is_empty());
        // The newest undone step is on top, so Redo starts with the one undone last.
        assert_eq!(titles(&repo.redo), ["C", "B", "A"]);

        let redone = repo.pop_redo().expect("the newest undone step");
        repo.push_undo_keep_redo(redone);
        assert_eq!(titles(&repo.undo), ["A"]);
        assert_eq!(titles(&repo.redo), ["C", "B"], "the steps not yet redone stay");
    }

    #[test]
    fn history_failure_clears_the_rest_of_its_stack() {
        let mut repo = Repo::new(PathBuf::new());
        for title in ["A", "B", "C"] {
            repo.record_step(step(title));
        }
        repo.pop_undo();
        repo.push_redo(step("C'"));
        assert!(repo.clear_on_failure(false), "older undo steps were dropped");
        assert!(repo.undo.is_empty());
        assert_eq!(titles(&repo.redo), ["C'"], "the redo stack is left alone by an undo failure");

        assert!(repo.clear_on_failure(true), "older redo steps were dropped");
        assert!(repo.redo.is_empty());
        assert!(!repo.clear_on_failure(true), "an empty stack has nothing to clear");
    }
}
