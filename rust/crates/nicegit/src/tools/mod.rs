//! Feature windows. Each tool is a self-contained window that reads the repository through
//! its own background tasks and changes it only through [`Ctx::act`], so every change runs
//! through the app's busy state and refreshes the repository afterwards.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use nicegit_core::diff::{DiffContext, DiffRequest};
use nicegit_core::external::ExternalTools;
use nicegit_core::{Branch, GitClient, Snapshot};

use crate::worker::ActionResult;

pub mod absorb;
pub mod agents;
pub mod apply_patch;
pub mod archive;
pub mod bisect;
pub mod blame;
pub mod branch_cleanup;
pub mod branch_compare;
pub mod command_log;
pub mod commit_search;
pub mod compare;
pub mod conflict;
pub mod content_search;
pub mod custom_output;
pub mod editor;
pub mod file_history;
pub mod git_settings;
pub mod gitflow;
pub mod github;
pub mod image_diff;
pub mod insights;
pub mod interactive_rebase;
pub mod launchpad;
pub mod lfs;
pub mod line_history;
pub mod pull_request_detail;
pub mod pull_request_files;
pub mod range_diff;
pub mod reflog;
pub mod repository_settings;
pub mod reset;
pub mod snapshots;
pub mod split_commit;
pub mod stash;
pub mod submodules;
pub mod terminal;
pub mod widgets;
pub mod worktrees;

/// Shown on a disabled diff tool item when no diff tool is configured.
pub fn diff_tool_hint() -> &'static str {
    crate::i18n::tr("No diff tool is set. Set one with `git config --global diff.tool <name>`.")
}

/// Shown on a disabled merge tool item when no merge tool is configured.
pub fn merge_tool_hint() -> &'static str {
    crate::i18n::tr("No merge tool is set. Set one with `git config --global merge.tool <name>`.")
}

/// A repository-changing action, run in the background by the app.
pub type Action = Box<dyn FnOnce(&GitClient, &Path) -> ActionResult + Send>;

/// An action that returns the undo record it made, like the app's `act_with_record`.
pub type RecordingAction =
    Box<dyn FnOnce(&GitClient, &Path) -> nicegit_core::Result<(Option<String>, Option<crate::app::Recorded>)> + Send>;

/// A pull request to check out, as a tool names it: the repository it is in, the remote its
/// pull request reads from, and the number, title, and author shown in the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckOutRequest {
    pub path: PathBuf,
    pub remote: String,
    pub number: u64,
    pub title: String,
    pub author: String,
}

/// What a tool asks the app to do once the current frame is drawn.
pub enum Request {
    ReviewAgent {
        task: String,
        base: String,
        head: String,
    },
    /// Run an action that changes the repository, then refresh. Ignored while another runs.
    Act {
        label: String,
        action: Action,
    },
    /// Like `Act`, but the branch move it makes is recorded so Undo can reverse it.
    ActRecording {
        label: String,
        title: String,
        detail: Option<String>,
        mode: nicegit_core::undo::UndoMode,
        action: Action,
    },
    /// Like `Act`, but the action returns the undo record it made, so Undo can reverse it.
    ActWithRecord {
        label: String,
        action: RecordingAction,
    },
    /// Offer `step` through the toolbar's Undo, described by `title` and `detail`.
    RecordUndo {
        title: String,
        detail: Option<String>,
        step: nicegit_core::undo::UndoStep,
    },
    /// Show a message in the status bar.
    Notice {
        text: String,
        is_error: bool,
    },
    /// Select a commit in the graph and show it in the inspector.
    SelectCommit(String),
    /// Open (or switch to) another repository or worktree.
    OpenRepository(PathBuf),
    /// Open another tool window.
    Open(Box<dyn ToolWindow>),
    /// Show a dialog over the window, such as the name for a stash being renamed.
    Dialog(Box<crate::ui::dialogs::Dialog>),
    /// Reload the repository.
    Refresh,
    /// Remembers how changed images are compared, in the app settings.
    SetImageDiffMode(image_diff::ImageDiffMode),
    /// Open a conflicted file, by its path, in the configured merge tool.
    OpenMergeTool(String),
    /// Switch to the repository the pull request is in, then open its Check out dialog.
    CheckOut(CheckOutRequest),
    /// Open the worktree and start a coding agent in a new terminal tab there.
    LaunchAgent {
        worktree: PathBuf,
        program: String,
        args: Vec<String>,
    },
    /// Ask to merge a branch into the checked-out one, with the usual preview and confirmation.
    Merge(Branch),
    /// Open Create pull request for a local branch.
    #[allow(clippy::enum_variant_names)]
    CreatePullRequest(String),
}

/// What a tool sees of the app each frame.
pub struct Ctx<'a> {
    pub checks: Option<std::sync::Arc<crate::ui::branch_checks::OpenRequests>>,
    /// The repository root.
    pub repo: &'a Path,
    /// The latest repository state. Tools capture what they need from it when an action is
    /// chosen, so the action can refuse if the repository changed in the meantime.
    pub snapshot: &'a Snapshot,
    /// No action is running; tools disable controls that change the repository otherwise.
    pub idle: bool,
    /// Another tool holds unsaved text, so actions that change the repository are refused.
    pub editor_unsaved: bool,
    /// Diffs leave out whitespace-only changes, following the app setting.
    pub ignore_whitespace: bool,
    requests: &'a mut Vec<Request>,
    /// Unchanged lines shown around each change, following the app setting.
    pub diff_context: DiffContext,
    /// The diff and merge tools the repository's configuration names, as last read.
    pub external: ExternalTools,
    /// How changed images are compared, following the app setting.
    pub image_diff_mode: image_diff::ImageDiffMode,
    /// How many days snapshots are kept, when the repository is saved in snapshots; `None` when
    /// they are off. See `Ctx::guard_rewrite`.
    pub snapshot_keep_days: Option<u64>,
}

impl<'a> Ctx<'a> {
    pub fn new(repo: &'a Path, snapshot: &'a Snapshot, idle: bool, requests: &'a mut Vec<Request>) -> Self {
        Self {
            repo,
            snapshot,
            idle,
            checks: None,
            editor_unsaved: false,
            ignore_whitespace: false,
            requests,
            diff_context: DiffContext::default(),
            external: ExternalTools::default(),
            image_diff_mode: image_diff::ImageDiffMode::default(),
            snapshot_keep_days: None,
        }
    }

    /// Remembers how changed images are compared, in the app settings.
    pub fn set_image_diff_mode(&mut self, mode: image_diff::ImageDiffMode) {
        self.requests.push(Request::SetImageDiffMode(mode));
    }

    /// Opens a conflicted file in the configured merge tool. The app refuses while an action runs
    /// or the editor has unsaved text.
    pub fn open_merge_tool(&mut self, path: impl Into<String>) {
        self.requests.push(Request::OpenMergeTool(path.into()));
    }

    /// Asks for the Check out dialog of a pull request in the repository at `request.path`. The app
    /// shows that repository first, and the dialog refuses to run if its checkout has moved.
    pub fn check_out_pull_request(&mut self, request: CheckOutRequest) {
        self.requests.push(Request::CheckOut(request));
    }

    /// Opens the worktree at `worktree` and starts `program` with `args` in a new terminal tab
    /// there. The app refuses while an action runs or the editor has unsaved text.
    pub fn launch_agent(&mut self, worktree: PathBuf, program: String, args: Vec<String>) {
        self.requests.push(Request::LaunchAgent { worktree, program, args });
    }

    /// Asks to merge `branch` into the checked-out branch, with the usual preview and confirmation.
    pub fn request_merge(&mut self, branch: Branch) {
        self.requests.push(Request::Merge(branch));
    }

    /// Opens Create pull request for the local branch named `name`.
    pub fn create_pull_request(&mut self, name: impl Into<String>) {
        self.requests.push(Request::CreatePullRequest(name.into()));
    }

    /// The diff options the app settings ask for: whitespace and context.
    pub fn diff_request(&self) -> DiffRequest {
        DiffRequest { ignore_whitespace: self.ignore_whitespace, context: self.diff_context }
    }

    /// Wraps an action that can overwrite or remove working files, so the files are saved as a
    /// snapshot first. Use it wherever a tool starts such an action, as `act` takes no snapshot.
    pub fn guard_rewrite<R>(
        &self,
        action: impl FnOnce(&GitClient, &Path) -> R + Send + 'static,
    ) -> impl FnOnce(&GitClient, &Path) -> R + Send + 'static {
        crate::autosnapshot::before_rewrite(self.snapshot_keep_days, action)
    }

    pub fn act(&mut self, label: impl Into<String>, action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static) {
        self.requests.push(Request::Act { label: label.into(), action: Box::new(action) });
    }

    /// Runs an action that moves the current branch and records it for Undo, reversed with `mode`.
    /// `detail` names what the action was done to, such as a commit or branch, for Undo's list.
    pub fn act_recording(
        &mut self,
        label: impl Into<String>,
        title: impl Into<String>,
        detail: Option<String>,
        mode: nicegit_core::undo::UndoMode,
        action: impl FnOnce(&GitClient, &Path) -> ActionResult + Send + 'static,
    ) {
        self.requests.push(Request::ActRecording { label: label.into(), title: title.into(), detail, mode, action: Box::new(action) });
    }

    /// Runs an action that returns its own undo record, such as deleting a stash.
    pub fn act_with_record(
        &mut self,
        label: impl Into<String>,
        action: impl FnOnce(&GitClient, &Path) -> nicegit_core::Result<(Option<String>, Option<crate::app::Recorded>)> + Send + 'static,
    ) {
        self.requests.push(Request::ActWithRecord { label: label.into(), action: Box::new(action) });
    }

    pub fn record_undo(&mut self, title: impl Into<String>, detail: Option<String>, step: nicegit_core::undo::UndoStep) {
        self.requests.push(Request::RecordUndo { title: title.into(), detail, step });
    }

    pub fn notice(&mut self, text: impl Into<String>, is_error: bool) {
        self.requests.push(Request::Notice { text: text.into(), is_error });
    }

    pub fn select_commit(&mut self, hash: impl Into<String>) {
        self.requests.push(Request::SelectCommit(hash.into()));
    }

    pub fn open_repository(&mut self, path: PathBuf) {
        self.requests.push(Request::OpenRepository(path));
    }

    pub fn open(&mut self, tool: Box<dyn ToolWindow>) {
        self.requests.push(Request::Open(tool));
    }

    pub fn open_dialog(&mut self, dialog: crate::ui::dialogs::Dialog) {
        self.requests.push(Request::Dialog(Box::new(dialog)));
    }

    pub fn refresh(&mut self) {
        self.requests.push(Request::Refresh);
    }
}

/// A feature window. The app draws it inside an `egui::Window` titled [`ToolWindow::title`].
pub trait ToolWindow {
    /// A stable identity; opening a tool whose id is already open brings that one forward.
    fn id(&self) -> String;
    fn title(&self) -> String;
    fn default_size(&self) -> egui::Vec2 {
        egui::vec2(760.0, 520.0)
    }
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Ctx);
    /// Return true to close the window, for example after a confirmed action.
    fn wants_close(&self) -> bool {
        false
    }
    /// True while the tool holds edits that would be lost, such as unsaved text in an editor.
    /// The app then refuses actions that could rewrite working files.
    fn has_unsaved_changes(&self) -> bool {
        false
    }
    /// True while the tool holds unsaved text for the file at `path`, such as a conflict editor's
    /// result. A merge tool for that file refuses to open while it is set. Unlike
    /// `has_unsaved_changes`, this does not block the tool's own saves, which are actions.
    fn has_unsaved_text_for(&self, _path: &str) -> bool {
        false
    }
    /// True while the tool shows something the user is reviewing, as the Mac app's sheets for
    /// stashes, repository settings, and conflicts did; automatic refreshes and the refresh for
    /// returning to the app wait until it closes.
    fn holds_refresh(&self) -> bool {
        self.has_unsaved_changes()
    }
    /// Called after the repository is reloaded, so the tool can reread its data.
    fn repository_changed(&mut self, _snapshot: &Snapshot) {}
}

/// A value computed on a background thread. Poll it each frame; it asks egui to repaint
/// when the value arrives.
pub struct Task<T> {
    receiver: Option<Receiver<T>>,
    value: Option<T>,
}

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
        Self { receiver: Some(receiver), value: None }
    }

    /// Like `spawn`, but `get` returns `stale` until the new value arrives.
    pub fn spawn_with(ctx: &egui::Context, stale: Option<T>, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let mut task = Self::spawn(ctx, work);
        task.value = stale;
        task
    }

    /// A task that already has its value.
    pub fn ready(value: T) -> Self {
        Self { receiver: None, value: Some(value) }
    }

    /// The value, once it has arrived.
    pub fn get(&mut self) -> Option<&T> {
        self.poll();
        self.value.as_ref()
    }

    #[allow(dead_code)]
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.poll();
        self.value.as_mut()
    }

    /// The value if it has already arrived, without polling for it.
    pub fn peek(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Whether the value is still on its way. A stale value from `spawn_with` does not count as
    /// arrived, unlike `is_pending`, which only asks whether there is any value.
    pub fn is_loading(&mut self) -> bool {
        self.poll();
        self.receiver.is_some()
    }

    pub fn is_pending(&mut self) -> bool {
        self.poll();
        self.value.is_none()
    }

    fn poll(&mut self) {
        if let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(value) => {
                    self.value = Some(value);
                    self.receiver = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.receiver = None,
            }
        }
    }
}

/// Runs a read-only Git query in the background for a tool.
pub fn query<T: Send + 'static>(
    ctx: &egui::Context,
    repo: &Path,
    work: impl FnOnce(&GitClient, &Path) -> nicegit_core::Result<T> + Send + 'static,
) -> Task<nicegit_core::Result<T>> {
    let repo = repo.to_path_buf();
    Task::spawn(ctx, move || work(&GitClient::new(), &repo))
}
