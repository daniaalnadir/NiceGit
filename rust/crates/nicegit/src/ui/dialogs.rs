//! Confirmations and short forms. Each captures what the user saw, so the action it runs can
//! refuse if the repository changed in the meantime.

use egui::{Key, RichText};
use egui_phosphor::regular as icon;
use nicegit_core::github::{issue_branch_name, DefaultBranchStart};
use nicegit_core::models::short;
use nicegit_core::{Branch, GitError, MergeStyle, Operation, Snapshot, Stash, StashOptions, StatusEntry};

use crate::app::NiceGitApp;
use crate::i18n::{tr, tr_count, tr_fmt};
use crate::theme;
use crate::tools::{widgets, Task};
use crate::ui::clone_picker::{ClonePicker, Picked};
use crate::ui::find_repositories::{self, Choice, FindState};

pub enum Pending {
    /// Checking out every folder of a sparse checkout, which ends the limit to some folders.
    ShowAllFolders,
    /// Downloading and installing a newer NiceGit, after the person confirms it.
    InstallUpdate {
        version: String,
    },
    Discard(StatusEntry),
    DiscardAll(Vec<StatusEntry>),
    /// Opening a file that can run as a program in the default app, after the person confirms.
    OpenProgram {
        path: std::path::PathBuf,
    },
    /// Discarding some of a file's unstaged lines, as indices into the review's lines.
    DiscardLines {
        lines: std::collections::BTreeSet<usize>,
        review: nicegit_core::staging::FileReview,
    },
    DeleteBranch {
        branch: Branch,
        force: bool,
    },
    /// Deleting the checked-out branch: switching to `target` first, as Git refuses otherwise.
    /// `head` is the commit shown when the confirmation opened.
    SwitchAndDeleteBranch {
        branch: Branch,
        target: Branch,
        head: Option<String>,
    },
    /// Several local branches chosen together, each with whether it was shown as unmerged.
    DeleteBranches {
        branches: Vec<(Branch, bool)>,
    },
    DeleteTag {
        name: String,
        tip: String,
    },
    DropStash(Stash),
    /// A custom action the person asked to confirm. The arguments are the words after expansion,
    /// as the confirmation showed them, and the branch and HEAD are those shown then.
    RunCustomAction {
        name: String,
        program: String,
        arguments: Vec<String>,
        show_output: bool,
        branch: String,
        head: Option<String>,
    },
    Merge {
        source: Branch,
        branch: String,
        head: Option<String>,
        /// Chosen in the confirmation, which starts as the default. Not remembered between dialogs.
        style: MergeStyle,
    },
    Rebase {
        onto: Branch,
        branch: String,
        head: Option<String>,
    },
    CherryPick {
        commits: Vec<String>,
        branch: String,
        head: Option<String>,
    },
    /// Checking out a branch that commits were dropped on, then cherry-picking them there. The
    /// cherry-pick is confirmed again once the branch is checked out, so the person sees it first.
    CheckOutAndCherryPick {
        branch: Branch,
        commits: Vec<String>,
    },
    Revert {
        commit: String,
        branch: String,
        head: Option<String>,
    },
    /// Reverting several marked commits as one sequence, newest first.
    RevertMany {
        commits: Vec<String>,
        branch: String,
        head: Option<String>,
    },
    /// Folding the staged changes into an older commit. The subject names it in the result.
    FixupInto {
        target: String,
        subject: String,
        branch: String,
        head: Option<String>,
    },
    Abort(Operation),
    /// Taking one side of every listed conflicted file. The paths are those shown when the
    /// confirmation opened; `side_name` is the side's name as the menus show it, in lower case.
    ResolveConflictsSide {
        paths: Vec<String>,
        incoming: bool,
        side_name: String,
    },
    UndoCommit {
        branch: String,
        head: String,
    },
    PushBranch {
        branch: Branch,
        remote: String,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
    },
    /// Restacking the branches still based on an earlier tip of the checked-out branch. The
    /// checkout and its tip are those the confirmation showed.
    Restack {
        outdated: crate::ui::stacks::Outdated,
    },
    /// Pushing the branches of a stack. The plan is what the confirmation listed, with each
    /// remote tip read for the lease.
    PushStack {
        pushes: Vec<nicegit_core::stack::StackPush>,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
        /// Whether the user ticked that they understand a push replacing remote branches.
        understood: bool,
    },
    /// Replacing the upstream branch with the current one. Everything shown is captured: the
    /// branch and HEAD, the upstream, the remote-tracking tip the user reviewed (the lease), and
    /// the remote's push addresses.
    ForcePush {
        branch: String,
        head: String,
        upstream: String,
        expected_remote_tip: String,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
        /// Whether the user ticked that they understand the push rewrites the remote's history.
        understood: bool,
    },
    Undo,
    Redo,
    RestoreFile {
        path: String,
        source: String,
        branch: String,
        head: Option<String>,
    },
    /// Restoring one file to its version in a stash, captured with the checkout it was shown on.
    RestoreFromStash {
        path: String,
        stash: Stash,
        untracked: bool,
        branch: String,
        head: Option<String>,
    },
    DeleteRemoteTag {
        tag: String,
        tip: String,
        remote: String,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
    },
    /// Deleting `branch` (named without its remote) from `remote`. `tip` is the remote-tracking
    /// tip shown when the branch was selected.
    DeleteRemoteBranch {
        remote: String,
        branch: String,
        tip: String,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
    },
    /// Pushing the tags `remote` lacks, as listed when the confirmation opened. Each tag carries
    /// the object ID its ref had then, and `addresses` are the remote's push addresses shown.
    PushTags {
        remote: String,
        tags: Vec<(String, String)>,
        addresses: std::collections::BTreeMap<String, Vec<String>>,
    },
    /// Pushing every local branch to `remote`, each to the branch of the same name. The branches
    /// carry the commit each pointed to when listed, and `addresses` are the remote's push addresses shown.
    PushBranches {
        remote: String,
        branches: Vec<(String, String)>,
        addresses: Vec<String>,
    },
    PopStash(Stash),
    /// Saving open tabs under the name of a workspace that already exists. The repositories are
    /// those shown when the name was entered.
    ReplaceWorkspace {
        name: String,
        repositories: Vec<std::path::PathBuf>,
    },
    /// Removing a saved workspace. Its folders are left alone.
    DeleteWorkspace {
        name: String,
    },
    /// Forgetting the listed recent repositories, as Clear all shows them. No folder is touched.
    ForgetRecent {
        paths: Vec<std::path::PathBuf>,
    },
}

pub enum InputKind {
    CreateBranch {
        branch: String,
        head: Option<String>,
    },
    CreateBranchFrom(Branch),
    /// A branch at the commit a stash was made on. The branch and HEAD are captured when the
    /// dialog opens, as Create branch's are.
    BranchFromStash {
        stash: Stash,
        branch: String,
        head: Option<String>,
    },
    RenameBranch(Branch),
    /// A lightweight tag, or an annotated one with a message. `push` is the remote to publish
    /// the tag to once it exists, or `None` to keep it local. The remotes and their push
    /// addresses are captured when the dialog opens, so the push checks what was shown.
    CreateTag {
        target: String,
        annotated: bool,
        /// Whether an annotated tag is signed with the user's signing key. It is kept while the tag is
        /// lightweight, but only an annotated tag is created signed.
        sign: bool,
        push: Option<String>,
        remotes: Vec<String>,
        push_addresses: std::collections::BTreeMap<String, Vec<String>>,
        /// The remote that is chosen when "Push to remote" is ticked.
        default_remote: Option<String>,
    },
    SaveStash,
    /// Renaming a stash. The stash is captured when the dialog opens, and the new name is stored
    /// against its commit, so the rename applies to the stash that was shown.
    RenameStash(Stash),
    /// Stashing the selected lines of an unstaged file, with the lines and the review they were
    /// chosen from, so the stash applies to the diff that was shown.
    StashLines {
        lines: std::collections::BTreeSet<usize>,
        review: nicegit_core::staging::FileReview,
    },
    /// Cloning. The destination follows the address until the person edits it or chooses one.
    /// The choices are the Options section's, which the defaults leave as a plain clone.
    Clone(CloneDestination, CloneChoices),
    /// Naming a workspace for the open tabs, which are captured in tab order when the dialog opens.
    SaveWorkspace {
        repositories: Vec<std::path::PathBuf>,
    },
}

/// The person's home folder, from `HOME` (or `USERPROFILE` on Windows). Tests set their own,
/// and have none unless they do, so the real one never leaks into a test.
pub(crate) fn home_folder() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    return TEST_HOME.with(|home| home.borrow().clone());
    #[cfg(not(test))]
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|home| !home.is_empty()).map(std::path::PathBuf::from)
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_HOME: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The Clone dialog's destination. While it is automatic it is the default folder joined with
/// the repository's name, and it follows the address as that is typed or picked.
#[derive(Clone, Default)]
pub struct CloneDestination {
    /// The destination last written from the default folder and the address.
    automatic: String,
    /// Set once the destination is typed or chosen; from then on the dialog leaves it alone.
    by_hand: bool,
}

impl CloneDestination {
    /// Writes the automatic destination for `url` into `destination`, unless it is the person's.
    fn follow(&mut self, folder: &std::path::Path, url: &str, destination: &mut String) {
        if self.by_hand || !(destination.is_empty() || *destination == self.automatic) {
            return;
        }
        let url = url.trim();
        let wanted = if url.is_empty() { String::new() } else { folder.join(repository_folder_name(url)).display().to_string() };
        *destination = wanted.clone();
        self.automatic = wanted;
    }
}

/// The Clone dialog's Options section: how much history, which file contents, and which folders.
/// Its default is a plain clone of the full history with every folder.
#[derive(Clone)]
pub struct CloneChoices {
    /// Whether only the latest commits are cloned, rather than the full history.
    pub latest_only: bool,
    /// The number of commits kept when `latest_only` is set, as typed.
    pub depth: String,
    /// Whether file contents are downloaded only when they are needed.
    pub on_demand: bool,
    /// Whether the checkout is limited to the folders typed in `folders`.
    pub only_folders: bool,
    /// The folders, one per line.
    pub folders: String,
}

impl Default for CloneChoices {
    fn default() -> Self {
        Self { latest_only: false, depth: "1".into(), on_demand: false, only_folders: false, folders: String::new() }
    }
}

impl CloneChoices {
    /// The Git options these choices make, or the first problem with them. Blank folder lines are
    /// ignored, so a trailing newline is not a problem.
    pub fn options(&self) -> Result<nicegit_core::client::CloneOptions, String> {
        let depth = if self.latest_only {
            match self.depth.trim().parse::<u32>() {
                Ok(depth) if (1..=100_000).contains(&depth) => Some(depth),
                _ => return Err(tr("Enter a number of commits from 1 to 100000.").into()),
            }
        } else {
            None
        };
        let sparse_folders = if self.only_folders {
            let folders: Vec<String> = self.folders.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_string).collect();
            if folders.is_empty() {
                return Err(tr("Type at least one folder, one per line.").into());
            }
            if let Some(problem) = folders.iter().find_map(|folder| nicegit_core::client::sparse_folder_problem(folder)) {
                return Err(problem.into());
            }
            folders
        } else {
            Vec::new()
        };
        Ok(nicegit_core::client::CloneOptions { depth, blobless: self.on_demand, sparse_folders })
    }
}

/// The Clone dialog's collapsed Options section, drawn under its destination. Returns whether the
/// choices make valid options; a problem is shown beside the choice it concerns.
fn clone_options(ui: &mut egui::Ui, choices: &mut CloneChoices) -> bool {
    let muted = theme::of(ui).muted;
    let warning = theme::of(ui).warning;
    let valid = choices.options().is_ok();
    egui::CollapsingHeader::new(tr("Options")).id_salt("clone-options").default_open(false).show(ui, |ui| {
        ui.label(RichText::new(tr("History")).color(muted));
        ui.horizontal(|ui| {
            if widgets::radio(ui, !choices.latest_only, tr("Full history")).clicked() {
                choices.latest_only = false;
            }
        });
        ui.horizontal(|ui| {
            if widgets::radio(ui, choices.latest_only, tr("Only the latest N commits")).clicked() {
                choices.latest_only = true;
            }
        });
        if choices.latest_only {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.label(tr("Number of commits"));
                ui.add(egui::TextEdit::singleline(&mut choices.depth).desired_width(90.0))
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Number of commits")));
            });
        }
        ui.label(RichText::new(tr("Faster for large projects. You can fetch the full history later.")).small().color(muted));
        ui.add_space(8.0);

        ui.label(RichText::new(tr("File contents")).color(muted));
        ui.horizontal(|ui| {
            if widgets::radio(ui, !choices.on_demand, tr("Download all files now")).clicked() {
                choices.on_demand = false;
            }
        });
        ui.horizontal(|ui| {
            if widgets::radio(ui, choices.on_demand, tr("Download file contents when needed")).clicked() {
                choices.on_demand = true;
            }
        });
        ui.label(
            RichText::new(tr(
                "Smaller and faster; Git downloads older file versions when you look at them. Needs a server that supports partial clone.",
            ))
            .small()
            .color(muted),
        );
        ui.add_space(8.0);

        ui.label(RichText::new(tr("Folders")).color(muted));
        ui.horizontal(|ui| {
            if widgets::radio(ui, !choices.only_folders, tr("All folders")).clicked() {
                choices.only_folders = false;
            }
        });
        ui.horizontal(|ui| {
            if widgets::radio(ui, choices.only_folders, tr("Only these folders")).clicked() {
                choices.only_folders = true;
            }
        });
        if choices.only_folders {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.add(
                    egui::TextEdit::multiline(&mut choices.folders)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("src\ndocs/guide"),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Folders, one per line")));
            });
            ui.label(RichText::new(tr("One folder per line, relative to the repository.")).small().color(muted));
        }
        if let Err(problem) = choices.options() {
            ui.label(RichText::new(problem).small().color(warning));
        }
    });
    valid
}

/// Names commits in a history detail: one commit by its short hash, several by their count.
fn commits_detail(commits: &[String]) -> String {
    match commits {
        [one] => short(one).to_string(),
        _ => tr_count("1 commit", "{count} commits", commits.len()),
    }
}

/// The folder a clone of `url` is named after: its last path segment without `.git`, such as
/// `app` for `https://github.com/acme/app.git` or `git@github.com:acme/app.git`.
pub fn repository_folder_name(url: &str) -> String {
    let name = url.trim().trim_end_matches(['/', '\\']).rsplit(['/', ':', '\\']).next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    // `.` and `..` would name the default folder itself or its parent, not a new folder in it.
    if name.is_empty() || name == "." || name == ".." {
        "repository".into()
    } else {
        name.into()
    }
}

/// Whether `path` is taken, so a clone into it would fail: it exists and is not an empty folder.
fn is_taken(path: &std::path::Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => path.exists(),
    }
}

pub enum Dialog {
    Confirm {
        title: String,
        message: String,
        button: String,
        pending: Pending,
    },
    Input {
        title: String,
        label: String,
        value: String,
        second_label: Option<String>,
        second: String,
        kind: InputKind,
    },
    Publish {
        remote: String,
    },
    /// A branch dropped onto the current branch: merge it in, or rebase onto it.
    Integrate {
        source: Branch,
    },
    /// Cherry-picking or reverting a merge needs the parent to compare against.
    ChooseParent {
        commit: String,
        subject: String,
        parents: Vec<(String, String)>,
        selected: usize,
        revert: bool,
        branch: String,
        head: Option<String>,
    },
    /// Rewrite the HEAD commit's message.
    EditMessage {
        message: String,
        branch: String,
        head: String,
    },
    /// Making a repository in `folder`, with its first branch, and whether to add a README and
    /// a first commit.
    NewRepository {
        folder: String,
        branch: String,
        readme: bool,
        first_commit: bool,
    },
    /// Checking out a GitHub pull request as a local branch named `local`. The remote's fetch
    /// addresses and the checkout's branch and HEAD are captured when the dialog opens.
    CheckOutPullRequest {
        remote: String,
        number: u64,
        title: String,
        author: String,
        local: String,
        fetch_addresses: Vec<String>,
        branch: String,
        head: Option<String>,
    },
    /// Starting work on a GitHub issue: a branch named `local` for it, created at the checkout's
    /// HEAD or at the remote's default branch. The checkout is captured when the dialog opens. The
    /// default branch is read in the background, and `default` holds its result once it arrives.
    StartIssueWork {
        remote: String,
        number: u64,
        title: String,
        local: String,
        from_default: bool,
        default: Task<Result<DefaultBranchStart, String>>,
        branch: String,
        head: Option<String>,
    },
    /// Looking for repositories inside `folder`, then listing the ones found, all checked, for the
    /// person to choose from. `open_tabs` says whether the chosen ones also open as tabs.
    FindRepositories {
        folder: std::path::PathBuf,
        state: FindState,
        open_tabs: bool,
    },
    /// A folder dropped on the window that is not a repository: offers to look inside it.
    FindOffer {
        folder: std::path::PathBuf,
    },
    /// A repository whose own Git settings run programs: asks before it is read.
    TrustRepository {
        path: std::path::PathBuf,
        settings: Vec<nicegit_core::repo_trust::RiskySetting>,
    },
}

impl Dialog {
    pub fn input(title: &str, label: &str, value: &str, kind: InputKind) -> Self {
        Dialog::Input { title: title.into(), label: label.into(), value: value.into(), second_label: None, second: String::new(), kind }
    }

    pub fn with_second(title: &str, label: &str, second_label: &str, kind: InputKind) -> Self {
        Dialog::Input {
            title: title.into(),
            label: label.into(),
            value: String::new(),
            second_label: Some(second_label.into()),
            second: String::new(),
            kind,
        }
    }

    pub fn clone_repository() -> Self {
        Self::with_second(
            tr("Clone repository"),
            tr("Repository URL or local path"),
            tr("Destination folder"),
            InputKind::Clone(CloneDestination::default(), CloneChoices::default()),
        )
    }

    /// The New repository dialog, with its first branch prefilled with `initial_branch`.
    pub fn new_repository(initial_branch: String) -> Self {
        Dialog::NewRepository { folder: String::new(), branch: initial_branch, readme: true, first_commit: true }
    }

    /// The Check out pull request dialog for pull request `number` on `remote`, with the local
    /// branch named by default from its title. The snapshot's checkout and remote address are
    /// captured now, so the checkout refuses if either has changed since.
    pub fn check_out_pull_request(remote: String, number: u64, title: String, author: String, snapshot: &Snapshot) -> Self {
        let local = nicegit_core::github::pull_request_branch_name(number, &title);
        Dialog::CheckOutPullRequest {
            fetch_addresses: snapshot.remote_fetch_addresses.get(&remote).cloned().unwrap_or_default(),
            remote,
            number,
            title,
            author,
            local,
            branch: snapshot.current_branch.clone(),
            head: snapshot.head_hash.clone(),
        }
    }

    /// The Start work dialog for issue `number` on `remote`, with its branch named from the title.
    /// The checkout's branch and HEAD are captured now; `default` is the remote's default branch,
    /// read in the background by the caller.
    pub fn start_issue_work(
        remote: String,
        number: u64,
        title: String,
        snapshot: &Snapshot,
        default: Task<Result<DefaultBranchStart, String>>,
    ) -> Self {
        let local = issue_branch_name(number, &title);
        Dialog::StartIssueWork {
            remote,
            number,
            title,
            local,
            from_default: false,
            default,
            branch: snapshot.current_branch.clone(),
            head: snapshot.head_hash.clone(),
        }
    }

    /// The New tag dialog for `target`, capturing the snapshot's remotes and push addresses now.
    pub fn new_tag(target: String, snapshot: &Snapshot) -> Self {
        let remotes = snapshot.remotes.clone();
        let default_remote = default_push_remote(&remotes, snapshot.upstream.as_deref());
        Self::with_second(
            tr("New tag"),
            tr("Tag name"),
            tr("Tag message"),
            InputKind::CreateTag {
                target,
                annotated: false,
                sign: false,
                push: None,
                remotes,
                push_addresses: snapshot.remote_push_addresses.clone(),
                default_remote,
            },
        )
    }
}

/// The remote a new tag is pushed to by default: the current branch's upstream remote, else
/// `origin`, else the first remote. `upstream` is a short name such as `origin/main`.
fn default_push_remote(remotes: &[String], upstream: Option<&str>) -> Option<String> {
    let upstream_remote = upstream.and_then(|upstream| {
        remotes
            .iter()
            .filter(|remote| upstream.strip_prefix(remote.as_str()).is_some_and(|rest| rest.starts_with('/')))
            .max_by_key(|remote| remote.len())
    });
    upstream_remote.or_else(|| remotes.iter().find(|remote| remote.as_str() == "origin")).or_else(|| remotes.first()).cloned()
}

impl Pending {
    fn destructive(&self) -> bool {
        matches!(
            self,
            Pending::Discard(_)
                | Pending::DiscardAll(_)
                | Pending::OpenProgram { .. }
                | Pending::DeleteBranch { .. }
                | Pending::SwitchAndDeleteBranch { .. }
                | Pending::DeleteBranches { .. }
                | Pending::DeleteTag { .. }
                | Pending::DeleteRemoteBranch { .. }
                | Pending::DropStash(_)
                | Pending::DeleteWorkspace { .. }
                | Pending::ForgetRecent { .. }
                | Pending::RestoreFromStash { .. }
                | Pending::Abort(_)
                | Pending::ForcePush { .. }
                | Pending::ResolveConflictsSide { .. }
        ) || self.rewrites_remote()
    }

    /// Whether confirming replaces history on a remote: a force push, or a stack push that
    /// replaces at least one remote branch.
    fn rewrites_remote(&self) -> bool {
        match self {
            Pending::ForcePush { .. } => true,
            Pending::PushStack { pushes, .. } => pushes.iter().any(|push| push.forced),
            _ => false,
        }
    }

    /// The "I understand" tick a push that rewrites a remote needs before it can run.
    fn understood_mut(&mut self) -> Option<&mut bool> {
        match self {
            Pending::ForcePush { understood, .. } => Some(understood),
            Pending::PushStack { pushes, understood, .. } if pushes.iter().any(|push| push.forced) => Some(understood),
            _ => None,
        }
    }
}

/// Remembered in Settings, so backporting several fixes keeps the same choice. Shown for a
/// cherry-pick, single or of a merge; a revert does not name the commit it came from.
fn record_origin_checkbox(ui: &mut egui::Ui, record_origin: &mut bool) {
    widgets::checkbox(ui, true, record_origin, tr("Note the original commit in each message")).on_hover_text(tr(
        "Adds “(cherry picked from commit …)” to each new commit's message, as git cherry-pick -x does. Useful when backporting a fix to another branch.",
    ));
}

/// The three ways a merge can combine the branch, with a note under the chosen one.
fn merge_style_choices(ui: &mut egui::Ui, style: &mut MergeStyle) {
    let choices = [
        (MergeStyle::Default, tr("Merge (fast-forward when possible)"), tr("Git follows this repository's merge.ff setting.")),
        (
            MergeStyle::NoFastForward,
            tr("Always create a merge commit"),
            tr("Records the merge with a merge commit even when the branch could move forward."),
        ),
        (
            MergeStyle::Squash,
            tr("Squash into staged changes"),
            tr("Stages the branch's changes without committing, so you can commit them as one new commit. The branch is not recorded as merged."),
        ),
    ];
    for (choice, title, note) in choices {
        if widgets::radio(ui, *style == choice, title).clicked() {
            *style = choice;
        }
        if *style == choice {
            ui.indent(title, |ui| {
                ui.label(RichText::new(note).small().color(theme::of(ui).muted));
            });
        }
    }
}

/// The most conflicted files the confirmation lists by name.
const LISTED_CONFLICTS: usize = 15;

/// The confirmation for taking one side of every conflicted file in `paths`.
pub fn resolve_conflicts_confirmation(paths: &[String], side: &str) -> (String, String, String) {
    let title = tr_fmt!("Take the {side} version for all conflicts?", side = side);
    // A side that deleted a file takes the deletion, so the file is removed rather than replaced.
    let mut message = tr_fmt!(
        "Each file is replaced with its {side} version and marked resolved. Changes from the other side in these files are discarded. A file that the {side} side deleted is removed instead.",
        side = side
    );
    for path in paths.iter().take(LISTED_CONFLICTS) {
        message.push_str("\n• ");
        message.push_str(path);
    }
    if paths.len() > LISTED_CONFLICTS {
        message.push_str(&format!("\n{}", tr_fmt!("…and {count} more", count = paths.len() - LISTED_CONFLICTS)));
    }
    (title, message, tr_fmt!("Take {side} versions", side = side))
}

/// The most tag names the push confirmation lists by name, for each of its two lists.
const LISTED_TAGS: usize = 20;

/// The title and message of the confirmation for pushing `missing` tags to `remote`. Tags the
/// remote already has at another object are named as skipped, never pushed.
pub fn push_tags_confirmation(remote: &str, missing: &[(String, String)], conflicting: &[String]) -> (String, String) {
    let count = missing.len();
    let title = if count == 1 {
        tr_fmt!("Push 1 tag to {remote}?", remote = remote)
    } else {
        tr_fmt!("Push {count} tags to {remote}?", count = count, remote = remote)
    };
    let mut message = tr_fmt!("These local tags are not on {remote} yet. Tags already on {remote} are never replaced.", remote = remote);
    for (name, _) in missing.iter().take(LISTED_TAGS) {
        message.push_str("\n• ");
        message.push_str(name);
    }
    if count > LISTED_TAGS {
        message.push_str(&format!("\n{}", tr_fmt!("…and {count} more", count = count - LISTED_TAGS)));
    }
    if !conflicting.is_empty() {
        let names: Vec<&str> = conflicting.iter().take(LISTED_TAGS).map(String::as_str).collect();
        let more = conflicting.len().saturating_sub(LISTED_TAGS);
        let listed = if more > 0 { tr_fmt!("{names}, and {count} more", names = names.join(", "), count = more) } else { names.join(", ") };
        message.push_str(&format!(
            "\n\n{}",
            tr_fmt!("Skipped, because {remote} has a different tag with the same name: {names}.", remote = remote, names = listed)
        ));
    }
    (title, message)
}

/// The title and message of the confirmation for pushing every local branch to `remote`, each to
/// the branch of the same name, with its short tip. Tags are not pushed.
pub fn push_branches_confirmation(remote: &str, branches: &[(String, String)]) -> (String, String) {
    let count = branches.len();
    let title = if count == 1 {
        tr_fmt!("Push 1 branch to {remote}?", remote = remote)
    } else {
        tr_fmt!("Push {count} branches to {remote}?", count = count, remote = remote)
    };
    let mut message = tr_fmt!(
        "Each local branch is pushed to the branch of the same name on {remote}. A branch that {remote} already has is only fast-forwarded, never forced. Tags are not pushed.",
        remote = remote
    );
    for (name, tip) in branches {
        message.push_str(&format!("\n• {name} ({})", short(tip)));
    }
    (title, message)
}

/// The notice after a branch push: what went up, what was already there, and what the remote refused.
fn branch_push_notice(remote: &str, report: &nicegit_core::settings::BranchPushReport) -> String {
    let count = |n: usize| tr_count("1 branch", "{count} branches", n);
    let mut parts = Vec::new();
    if !report.pushed.is_empty() {
        parts.push(tr_fmt!("Pushed {branches} to {remote}.", branches = count(report.pushed.len()), remote = remote));
    }
    if !report.up_to_date.is_empty() {
        parts.push(tr_fmt!("{branches} already up to date on {remote}.", branches = count(report.up_to_date.len()), remote = remote));
    }
    if !report.rejected.is_empty() {
        parts.push(tr_fmt!(
            "{remote} refused {branches}: {names}. Nothing was forced, so fetch and review them.",
            remote = remote,
            branches = count(report.rejected.len()),
            names = report.rejected.join(", ")
        ));
    }
    parts.join(" ")
}

/// The notice for a bulk resolution: how many files took the side, and which could not be
/// resolved, so the person can open them in the conflict editor.
fn resolve_conflicts_notice(report: &nicegit_core::conflict::ResolveReport, side: &str) -> String {
    let resolved = report.resolved.len();
    let mut text = tr_count("Resolved 1 file with the {side} version.", "Resolved {count} files with the {side} version.", resolved)
        .replace("{side}", side);
    if !report.failed.is_empty() {
        let names: Vec<&str> = report.failed.iter().map(|(path, _)| path.as_str()).collect();
        let problem = tr_fmt!(
            "{count} could not be resolved: {names} (open them in the conflict editor).",
            count = report.failed.len(),
            names = names.join(", ")
        );
        text.push_str(&format!(" {problem}"));
    }
    text
}

impl NiceGitApp {
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            // The GitHub picker belongs to the Clone dialog, so it closes with it.
            self.clone_picker = None;
            return;
        };
        let mut close = false;
        let mut run = false;
        let mut integrate: Option<bool> = None;
        // The Clone dialog's "From GitHub…" button asks for the picker, which is drawn over the dialog.
        let mut open_picker = false;
        // The force push confirmation's "Compare with remote" link: the remote tip and the local tip.
        let mut compare_remote: Option<(String, String)> = None;
        // The trust prompt's answer: true to open the repository, false to close its tab.
        let mut trust_answer: Option<bool> = None;
        let picker_open = self.clone_picker.is_some();
        let published = self.head_published();
        let mut snapshot_commits: Vec<(String, String)> = Vec::new();
        if let Some(snapshot) = self.snapshot() {
            snapshot_commits = snapshot.commits.iter().map(|c| (c.hash.clone(), c.subject.clone())).collect();
        }
        let modal = crate::ui::windows::modal(ctx, egui::Id::unique("dialog"), |ui| {
            ui.set_width(512.0_f32.min(ui.ctx().content_rect().width() - 64.));
            let c = crate::ui::reading_colors(ui);
            match &mut dialog {
                Dialog::Confirm { title, message, button, pending } => {
                    ui.horizontal(|ui| {
                        let (glyph, color) = if pending.destructive() { (icon::WARNING, c.danger) } else { (icon::QUESTION, c.accent) };
                        ui.label(RichText::new(glyph).size(22.0).color(color));
                        ui.heading(title.as_str());
                    });
                    ui.add_space(8.0);
                    // Rewriting a remote's history affects everyone who uses the branch, so it says so first.
                    if pending.rewrites_remote() {
                        widgets::callout(
                            ui,
                            tr("Force pushing is a dangerous operation. It rewrites the branch's history on the remote, and anyone who already has the removed commits will need to repair their copy."),
                            true,
                        );
                        ui.add_space(8.0);
                    }
                    ui.label(message.as_str());
                    // A force push can be compared with the remote tip it would replace.
                    if let Pending::ForcePush { expected_remote_tip, head, .. } = pending {
                        if ui.link(tr("Compare with remote")).on_hover_text(tr("Shows which commits the remote would lose")).clicked() {
                            compare_remote = Some((expected_remote_tip.clone(), head.clone()));
                        }
                    }
                    // A custom action's exact command: the program, then each argument on its own line.
                    if let Pending::RunCustomAction { program, arguments, .. } = pending {
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical().id_salt("custom-action-command").max_height(180.0).auto_shrink([false, true]).show(
                            ui,
                            |ui| {
                                for line in std::iter::once(program.as_str()).chain(arguments.iter().map(String::as_str)) {
                                    ui.label(RichText::new(line).monospace());
                                }
                            },
                        );
                    }
                    // A merge can be made in three ways, and the confirm button says what the chosen one does.
                    if let Pending::Merge { style, .. } = pending {
                        ui.add_space(12.0);
                        merge_style_choices(ui, style);
                        *button = if *style == MergeStyle::Squash { tr("Squash") } else { tr("Merge") }.to_string();
                    }
                    if matches!(pending, Pending::CherryPick { .. }) {
                        ui.add_space(12.0);
                        record_origin_checkbox(ui, &mut self.settings.cherry_pick_record_origin);
                    }
                    // A push that rewrites a remote runs only once the user ticks that they understand.
                    let mut allowed = true;
                    if let Some(understood) = pending.understood_mut() {
                        ui.add_space(12.0);
                        widgets::checkbox(ui, true, understood, tr("I understand this rewrites history on the remote"));
                        allowed = *understood;
                    }
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        let confirm = if pending.destructive() {
                            widgets::danger_button(ui, button, allowed)
                        } else {
                            widgets::primary_button(ui, button, allowed)
                        };
                        if confirm.clicked() {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Input { title, label, value, second_label, second, kind } => {
                    ui.heading(title.as_str());
                    ui.add_space(8.0);
                    ui.label(RichText::new(label.as_str()).color(c.muted));
                    // The Clone dialog's address field has a "From GitHub…" button beside it.
                    let first = if matches!(kind, InputKind::Clone(..)) {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let pick = ui
                                    .button(format!("{}  {}", icon::GITHUB_LOGO, tr("From GitHub…")))
                                    .on_hover_text(tr("Choose one of your GitHub repositories"));
                                pick.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Choose a GitHub repository")));
                                if pick.clicked() {
                                    open_picker = true;
                                }
                                widgets::text_field(ui, value, "")
                            })
                            .inner
                        })
                        .inner
                    } else {
                        widgets::text_field(ui, value, "")
                    };
                    let first_label = label.clone();
                    first.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &first_label));
                    if ui.memory(|m| m.focused().is_none()) {
                        first.request_focus();
                    }
                    // A branch or tag name is checked as it is typed, so a refused name is
                    // explained before OK rather than after.
                    let names_a_ref = matches!(
                        kind,
                        InputKind::CreateBranch { .. }
                            | InputKind::CreateBranchFrom(_)
                            | InputKind::BranchFromStash { .. }
                            | InputKind::RenameBranch(_)
                            | InputKind::CreateTag { .. }
                    );
                    let name_problem = names_a_ref.then(|| crate::git_ext::ref_name_problem(value.trim())).flatten();
                    if let Some(problem) = name_problem {
                        ui.label(RichText::new(problem).small().color(c.warning));
                    }
                    // Saving under a saved workspace's name asks first, so the note says what happens.
                    if matches!(kind, InputKind::SaveWorkspace { .. }) && self.settings.workspaces.iter().any(|w| w.name == value.trim()) {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(tr("A workspace with this name exists. You will be asked to replace it.")).small().color(c.muted),
                        );
                    }
                    if matches!(kind, InputKind::BranchFromStash { .. }) {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(tr(
                                "Creates the branch at the commit this stash was made on, switches to it, applies the stash, and removes the stash once it applies.",
                            ))
                            .small()
                            .color(c.muted),
                        );
                    }
                    if matches!(kind, InputKind::RenameStash(_)) {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(tr("The stash keeps its changes. Once renamed, it moves to the top of the list."))
                                .small()
                                .color(c.muted),
                        );
                    }
                    // A stash's options sit under its message, and are remembered in Settings. Staged-only
                    // takes neither of the other two choices, so they are unavailable while it is ticked.
                    if matches!(kind, InputKind::SaveStash) {
                        ui.add_space(6.0);
                        let staged_only = self.settings.stash_staged_only;
                        widgets::checkbox(ui, !staged_only, &mut self.settings.stash_include_untracked, tr("Include untracked files"))
                            .on_hover_text(tr("New files that Git does not track yet are saved in the stash and removed from the folder."));
                        widgets::checkbox(ui, !staged_only, &mut self.settings.stash_keep_index, tr("Keep staged changes")).on_hover_text(tr(
                            "Staged changes stay staged and in your files, and only unstaged changes leave your files. The stash still holds a copy of the staged changes, as Git's --keep-index does.",
                        ));
                        widgets::checkbox(ui, true, &mut self.settings.stash_staged_only, tr("Stash only staged changes")).on_hover_text(tr(
                            "Saves the staged changes only. Unstaged and untracked changes stay in your files. A file with both staged and unstaged changes must be staged or unstaged in full first.",
                        ));
                    }
                    let mut show_second = second_label.is_some();
                    if let InputKind::CreateTag { annotated, sign, push, remotes, default_remote, .. } = kind {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if widgets::radio(ui, !*annotated, tr("Lightweight")).clicked() {
                                *annotated = false;
                            }
                            if widgets::radio(ui, *annotated, tr("Annotated, with a message")).clicked() {
                                *annotated = true;
                            }
                        });
                        show_second = *annotated;
                        // Only an annotated tag can be signed. A lightweight tag shows the box unticked, and
                        // the choice is kept for when the tag is annotated again.
                        let mut signing = *annotated && *sign;
                        let signing_changed = widgets::checkbox(ui, *annotated, &mut signing, tr("Sign with your signing key"))
                            .on_hover_text(tr(
                                "Git signs the tag with your configured signing key (user.signingKey and gpg.format), as `git tag --sign` does.",
                            ))
                            .changed();
                        if signing_changed {
                            *sign = signing;
                        }
                        if !remotes.is_empty() {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                let mut ticked = push.is_some();
                                widgets::checkbox(ui, true, &mut ticked, tr("Push to")).widget_info(move || {
                                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, ticked, tr("Push to remote"))
                                });
                                // Ticking the box chooses the default remote; the picker only changes it while ticked.
                                let mut chosen = push.clone().or_else(|| default_remote.clone()).unwrap_or_default();
                                if let [only] = remotes.as_slice() {
                                    let text = RichText::new(only.as_str());
                                    ui.label(if ticked { text } else { text.color(c.muted) });
                                    chosen = only.clone();
                                } else {
                                    ui.add_enabled_ui(ticked, |ui| {
                                        egui::ComboBox::from_id_salt("tag-push-remote").selected_text(chosen.as_str()).show_ui(ui, |ui| {
                                            for remote in remotes.iter() {
                                                ui.selectable_value(&mut chosen, remote.clone(), remote.as_str());
                                            }
                                        });
                                    });
                                }
                                *push = ticked.then_some(chosen);
                            });
                        }
                    }
                    let tag_needs_message = matches!(kind, InputKind::CreateTag { annotated: true, .. }) && second.trim().is_empty();
                    // While the destination is still automatic, the default folder and the address give it.
                    // Before a first clone sets a default folder, the home folder stands in, so the
                    // destination is never left empty for a newcomer to puzzle over.
                    let clone_folder = self.settings.clone_folder.clone().or_else(home_folder);
                    if let (InputKind::Clone(destination, _), Some(folder)) = (&mut *kind, clone_folder.as_deref()) {
                        destination.follow(folder, value.as_str(), second);
                    }
                    let mut edited_destination = false;
                    let mut chose_destination = false;
                    if let Some(second_label) = second_label.as_ref().filter(|_| show_second) {
                        ui.add_space(6.0);
                        ui.label(RichText::new(second_label.as_str()).color(c.muted));
                        ui.horizontal(|ui| {
                            let browse = matches!(kind, InputKind::Clone(..));
                            let width = ui.available_width() - if browse { 90.0 } else { 0.0 };
                            if matches!(kind, InputKind::CreateTag { .. }) {
                                ui.add(egui::TextEdit::multiline(second).desired_rows(3).desired_width(width))
                                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Tag message")));
                            } else {
                                let second_name = second_label.clone();
                                let response = ui.add(egui::TextEdit::singleline(second).desired_width(width));
                                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &second_name));
                                edited_destination = response.changed();
                            }
                            if browse && ui.button(tr("Choose…")).clicked() {
                                if let Some(folder) = crate::file_dialog::pick_folder(tr("Clone into")) {
                                    *second = folder.join(repository_folder_name(value.as_str())).display().to_string();
                                    chose_destination = true;
                                }
                            }
                        });
                        if edited_destination || chose_destination {
                            if let InputKind::Clone(destination, _) = &mut *kind {
                                destination.by_hand = true;
                            }
                        }
                        if let InputKind::Clone(destination, _) = &*kind {
                            let path = std::path::PathBuf::from(second.trim());
                            if !destination.by_hand && !second.trim().is_empty() && is_taken(&path) {
                                ui.label(
                                    RichText::new(tr_fmt!("{path} already exists; choose another folder.", path = path.display()))
                                        .color(c.muted),
                                );
                            }
                        }
                    }
                    // The Clone dialog's Options section, which the defaults leave as a plain clone.
                    let mut options_valid = true;
                    if let InputKind::Clone(_, choices) = &mut *kind {
                        ui.add_space(8.0);
                        options_valid = clone_options(ui, choices);
                    }
                    ui.add_space(16.0);
                    // While the GitHub picker is open, Enter belongs to it, not to this dialog.
                    let enter = !picker_open && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                    ui.horizontal(|ui| {
                        // A stash's message is optional: Git names one after the branch when it is empty.
                        let optional = matches!(kind, InputKind::SaveStash | InputKind::StashLines { .. });
                        let needs_destination = matches!(kind, InputKind::Clone(..)) && second.trim().is_empty();
                        let ready = (optional || !value.trim().is_empty())
                            && !tag_needs_message
                            && !needs_destination
                            && name_problem.is_none()
                            && options_valid;
                        let ok_label = match kind {
                            InputKind::CreateTag { push: Some(_), .. } => tr("Create and push"),
                            InputKind::BranchFromStash { .. } => tr("Create branch"),
                            InputKind::StashLines { .. } => tr("Stash"),
                            _ => tr("OK"),
                        };
                        if widgets::primary_button(ui, ok_label, ready).clicked() || (enter && ready) {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Integrate { source } => {
                    let current = self.snapshot().map(|s| s.current_branch.clone()).unwrap_or_default();
                    ui.heading(tr_fmt!("Integrate {branch}", branch = source.display_name()));
                    ui.add_space(8.0);
                    ui.label(tr_fmt!(
                        "Merge {source} into {current}, or replay {current}'s commits on top of it?",
                        source = source.display_name(),
                        current = current
                    ));
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, &format!("{}  {}", icon::GIT_MERGE, tr("Merge…")), true).clicked() {
                            integrate = Some(false);
                        }
                        if ui.button(format!("{}  {}", icon::GIT_PULL_REQUEST, tr("Rebase…"))).clicked() {
                            integrate = Some(true);
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::ChooseParent { subject, parents, selected, revert, .. } => {
                    ui.heading(if *revert { tr("Revert a merge") } else { tr("Cherry-pick a merge") });
                    ui.add_space(8.0);
                    ui.label(tr_fmt!("“{subject}” has {count} parents. Choose the one its changes are measured against; usually the first, the branch it was merged into.", subject = subject, count = parents.len()));
                    ui.add_space(6.0);
                    for (index, (hash, parent_subject)) in parents.iter().enumerate() {
                        let subject = if parent_subject.is_empty() {
                            snapshot_commits.iter().find(|(h, _)| h == hash).map(|(_, s)| s.clone()).unwrap_or_default()
                        } else {
                            parent_subject.clone()
                        };
                        let label = tr_fmt!(
                            "Parent {number} · {commit} {subject}",
                            number = index + 1,
                            commit = nicegit_core::models::short(hash),
                            subject = subject
                        );
                        if widgets::radio(ui, *selected == index, label).clicked() {
                            *selected = index;
                        }
                    }
                    if !*revert {
                        ui.add_space(12.0);
                        record_origin_checkbox(ui, &mut self.settings.cherry_pick_record_origin);
                    }
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, if *revert { tr("Revert") } else { tr("Cherry-pick") }, true).clicked() {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::EditMessage { message, .. } => {
                    ui.heading(tr("Edit commit message"));
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(tr("Only the message changes; staged and unstaged edits are left out. The commit gets a new ID."))
                            .color(c.muted),
                    );
                    if published {
                        widgets::callout(
                            ui,
                            tr("This commit is already on a remote. Changing its message rewrites it, so others who pulled it will need to reconcile."),
                            true,
                        );
                    }
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::multiline(message).desired_rows(6).desired_width(f32::INFINITY));
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, tr("Save message"), !message.trim().is_empty()).clicked() {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Publish { remote } => {
                    ui.heading(tr("Publish branch"));
                    ui.add_space(8.0);
                    let branch = self.snapshot().map(|s| s.current_branch.clone()).unwrap_or_default();
                    ui.label(tr_fmt!("Push {branch} to a remote and track it there.", branch = branch));
                    ui.add_space(6.0);
                    let remotes = self.snapshot().map(|s| s.remotes.clone()).unwrap_or_default();
                    egui::ComboBox::from_label(tr("Remote")).selected_text(remote.as_str()).show_ui(ui, |ui| {
                        for name in remotes {
                            ui.selectable_value(remote, name.clone(), name);
                        }
                    });
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, tr("Publish"), true).clicked() {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::NewRepository { folder, branch, readme, first_commit } => {
                    ui.heading(tr("New repository"));
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Folder")).color(c.muted));
                    let folder_field = ui
                        .horizontal(|ui| {
                            let width = ui.available_width() - 90.0;
                            let field = ui.add(egui::TextEdit::singleline(folder).desired_width(width));
                            if ui.button(tr("Choose…")).clicked() {
                                if let Some(picked) = crate::file_dialog::pick_folder(tr("Choose a folder for the new repository")) {
                                    *folder = picked.display().to_string();
                                }
                            }
                            field
                        })
                        .inner;
                    folder_field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Folder")));
                    if ui.memory(|m| m.focused().is_none()) {
                        folder_field.request_focus();
                    }
                    ui.label(RichText::new(tr("The folder is created if it does not exist.")).small().color(c.muted));
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Initial branch")).color(c.muted));
                    let branch_field = widgets::text_field(ui, branch, "");
                    branch_field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Initial branch")));
                    // The name is checked as it is typed, as the branch dialogs check theirs.
                    let problem = crate::git_ext::ref_name_problem(branch.trim());
                    if let Some(problem) = problem {
                        ui.label(RichText::new(problem).small().color(c.warning));
                    }
                    ui.add_space(8.0);
                    widgets::checkbox(ui, true, readme, tr("Add a README"))
                        .on_hover_text(tr("A README.md with the folder's name as its heading. An existing README is kept as it is."));
                    widgets::checkbox(ui, true, first_commit, tr("Make a first commit"))
                        .on_hover_text(tr("Commits the README as “Initial commit”, or an empty commit when there is no README."));
                    // The dialog's Create waits for the built-in editor's unsaved text, as the
                    // other actions that change the repository do.
                    let editing = self.has_unsaved_editor();
                    if editing {
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("Save or close the file you are editing first.")).small().color(c.warning));
                    }
                    ui.add_space(16.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                    let ready =
                        !folder.trim().is_empty() && !branch.trim().is_empty() && problem.is_none() && !editing && self.busy.is_none();
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, tr("Create"), ready).clicked() || (enter && ready) {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::CheckOutPullRequest { remote, number, title, author, local, .. } => {
                    ui.heading(tr_fmt!("Check out pull request #{number}", number = number));
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(title.as_str()).strong()).wrap());
                    let by =
                        if author.is_empty() { tr("by an unknown author").to_string() } else { tr_fmt!("by {author}", author = author) };
                    ui.label(RichText::new(by).small().color(c.muted));
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Local branch")).color(c.muted));
                    let field = widgets::text_field(ui, local, "");
                    field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Local branch")));
                    // The name is checked as it is typed, as the branch dialogs check theirs.
                    let problem = crate::git_ext::ref_name_problem(local.trim());
                    if let Some(problem) = problem {
                        ui.label(RichText::new(problem).small().color(c.warning));
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr_fmt!(
                            "Fetches pull request #{number} from {remote} into this new branch, then switches to it. The branch gets no upstream, because the pull request may come from a fork. An existing branch with this name is used only if it already points at the pull request.",
                            number = number,
                            remote = remote
                        ))
                        .small()
                        .color(c.muted),
                    );
                    // The Check out button waits for the built-in editor's unsaved text, as the
                    // other actions that change the checkout do.
                    let editing = self.has_unsaved_editor();
                    if editing {
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("Save or close the file you are editing first.")).small().color(c.warning));
                    }
                    ui.add_space(16.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                    let ready = !local.trim().is_empty() && problem.is_none() && !editing && self.busy.is_none();
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, tr("Check out"), ready).clicked() || (enter && ready) {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::StartIssueWork { remote, number, title, local, from_default, default, .. } => {
                    ui.heading(tr_fmt!("Start work on issue #{number}", number = number));
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(title.as_str()).strong()).wrap());
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Branch")).color(c.muted));
                    let field = widgets::text_field(ui, local, "");
                    field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Branch")));
                    // The name is checked as it is typed, as the branch dialogs check theirs.
                    let problem = crate::git_ext::ref_name_problem(local.trim());
                    if let Some(problem) = problem {
                        ui.label(RichText::new(problem).small().color(c.warning));
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Start from")).color(c.muted));
                    // The remote's default branch is read in the background, so its choice waits for it.
                    let default_state = default.get().cloned();
                    if ui.radio(!*from_default, tr("Current HEAD")).clicked() {
                        *from_default = false;
                    }
                    match &default_state {
                        None => {
                            ui.add_enabled(false, egui::RadioButton::new(false, tr("Default branch (loading…)")));
                        }
                        Some(Ok(start)) => {
                            if ui
                                .radio(
                                    *from_default,
                                    tr_fmt!("{remote}/{branch} (the default branch)", remote = remote, branch = start.branch),
                                )
                                .clicked()
                            {
                                *from_default = true;
                            }
                        }
                        Some(Err(message)) => {
                            ui.add_enabled(false, egui::RadioButton::new(false, tr_fmt!("{remote}'s default branch", remote = remote)));
                            ui.add(egui::Label::new(RichText::new(message).small().color(c.danger)).wrap());
                        }
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr(
                            "Creates the branch and switches to it, carrying your changes across as Create branch does. The branch gets no upstream. A branch that already exists is not replaced.",
                        ))
                        .small()
                        .color(c.muted),
                    );
                    // The Start work button waits for the built-in editor's unsaved text, as the
                    // other actions that change the checkout do.
                    let editing = self.has_unsaved_editor();
                    if editing {
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("Save or close the file you are editing first.")).small().color(c.warning));
                    }
                    ui.add_space(16.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                    let start_ready = !*from_default || matches!(default_state, Some(Ok(_)));
                    let ready = !local.trim().is_empty() && problem.is_none() && !editing && self.busy.is_none() && start_ready;
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, tr("Start work"), ready).clicked() || (enter && ready) {
                            run = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::FindRepositories { folder, state, open_tabs } => {
                    match find_repositories::show(ui, folder.as_path(), state, open_tabs) {
                        Choice::Pending => {}
                        Choice::Close => close = true,
                        Choice::Add => run = true,
                    }
                }
                Dialog::FindOffer { .. } => match find_repositories::show_offer(ui) {
                    Choice::Pending => {}
                    Choice::Close => close = true,
                    Choice::Add => run = true,
                },
                Dialog::TrustRepository { path, settings } => match crate::ui::trust::show(ui, path, settings) {
                    crate::ui::trust::TrustChoice::Pending => {}
                    crate::ui::trust::TrustChoice::Trust => trust_answer = Some(true),
                    crate::ui::trust::TrustChoice::Decline => trust_answer = Some(false),
                },
            }
        });
        if modal.should_close() && !picker_open {
            // Dismissing the trust prompt is the same as "Don't open", so the tab never waits unseen.
            if matches!(dialog, Dialog::TrustRepository { .. }) {
                trust_answer = Some(false);
            }
            close = true;
        }
        if open_picker {
            self.clone_picker = Some(ClonePicker::new(&self.settings.github_enterprise_hosts));
        }
        if let Some(picker) = self.clone_picker.as_mut() {
            match picker.show(ctx) {
                Some(Picked::Url(url)) => {
                    if let Dialog::Input { value, .. } = &mut dialog {
                        *value = url;
                    }
                    self.clone_picker = None;
                }
                Some(Picked::Close) => self.clone_picker = None,
                None => {}
            }
        }
        // The link leaves the confirmation open. The comparison window then takes the next click,
        // which, as with any click outside the confirmation, closes it.
        if let Some((old, new)) = compare_remote {
            self.open_tool(Box::new(crate::tools::range_diff::RangeDiffWindow::new(crate::tools::range_diff::Start::Tips { old, new })));
        }
        if let (Some(trust), Dialog::TrustRepository { path, settings }) = (trust_answer, &dialog) {
            let (path, settings) = (path.clone(), settings.clone());
            self.answer_trust(path, settings, trust);
            return;
        }
        if let (Some(rebase), Dialog::Integrate { source }) = (integrate, &dialog) {
            let source = source.clone();
            if rebase {
                self.request_rebase(source);
            } else {
                self.request_merge(source);
            }
            return;
        }
        if run {
            match dialog {
                Dialog::Confirm { pending, .. } => self.run_pending(pending),
                Dialog::Input { kind, value, second, .. } => self.run_input(kind, value, second),
                Dialog::Integrate { .. } => {}
                Dialog::FindOffer { folder } => self.start_find(ctx, folder),
                // Answered above, before the dialog would be run.
                Dialog::TrustRepository { .. } => {}
                Dialog::FindRepositories { state, open_tabs, .. } => {
                    if let FindState::Done { found, .. } = state {
                        let chosen: Vec<std::path::PathBuf> =
                            found.into_iter().filter(|repository| repository.checked).map(|repository| repository.path).collect();
                        self.add_found_repositories(chosen, open_tabs);
                    }
                }
                Dialog::ChooseParent { commit, selected, revert, branch, head, .. } => {
                    let operation = if revert { Operation::Revert } else { Operation::CherryPick };
                    let title = if revert { "Revert" } else { "Cherry-pick" };
                    let record_origin = !revert && self.settings.cherry_pick_record_origin;
                    self.act_recording_detail(
                        title,
                        title,
                        Some(short(&commit).to_string()),
                        self.guard_rewrite(move |client, path| {
                            let expected =
                                nicegit_core::rebase::Expectation { branch: Some(&branch), head: head.as_deref(), source_branch: None };
                            client.start(operation, &commit, Some(selected + 1), record_origin, expected, path).map(|_| None)
                        }),
                    );
                }
                Dialog::EditMessage { message, branch, head } => {
                    self.act_recording_detail("Edit message", "Edit message", crate::app::summary_of(&message), move |client, path| {
                        client.amend_message(&message, &branch, &head, path).map(|_| Some(tr("Updated the commit message.").into()))
                    });
                }
                Dialog::NewRepository { folder, branch, readme, first_commit } => {
                    self.create_new_repository(folder, branch, readme, first_commit);
                }
                Dialog::CheckOutPullRequest { remote, number, local, fetch_addresses, branch, head, .. } => {
                    let local = local.trim().to_string();
                    let notice = tr_fmt!("Checked out pull request #{number} as {local}.", number = number, local = local);
                    self.act(
                        &format!("Check out pull request #{number}"),
                        self.guard_rewrite(move |client, path| {
                            client
                                .checkout_pull_request(&remote, number, &local, &fetch_addresses, &branch, head.as_deref(), path)
                                .map(|_| Some(notice))
                        }),
                    );
                }
                Dialog::StartIssueWork { number, local, from_default, mut default, branch, head, .. } => {
                    // The default branch is used only with its tip as it was read, which the core checks again.
                    let source = if from_default { default.get().and_then(|result| result.as_ref().ok()).cloned() } else { None };
                    if from_default && source.is_none() {
                        self.notify(tr("The remote's default branch is not ready yet. Try again in a moment."), true);
                    } else {
                        let local = local.trim().to_string();
                        let notice = tr_fmt!("Started work on issue #{number} on {local}.", number = number, local = local);
                        self.act(
                            &format!("Start work on issue #{number}"),
                            self.guard_rewrite(move |client, path| {
                                client.start_issue_branch(&local, source.as_ref(), &branch, head.as_deref(), path).map(|_| Some(notice))
                            }),
                        );
                    }
                }
                Dialog::Publish { remote } => {
                    if let Some(snapshot) = self.snapshot().cloned() {
                        self.act("Publish", move |client, path| {
                            client.publish(&remote, &snapshot, path).map(|_| {
                                Some(tr_fmt!("Published {branch} to {remote}.", branch = snapshot.current_branch, remote = remote))
                            })
                        });
                    }
                }
            }
        } else if !close {
            self.dialog = Some(dialog);
        }
    }

    pub fn run_pending(&mut self, pending: Pending) {
        match pending {
            Pending::Restack { outdated } => self.run_restack(outdated),
            Pending::PushStack { pushes, addresses, understood } => {
                if understood || !pushes.iter().any(|push| push.forced) {
                    self.run_push_stack(pushes, addresses);
                }
            }
            Pending::InstallUpdate { version } => self.start_install(version),
            Pending::OpenProgram { path } => crate::ui::changes::open_in_default_app(&path),
            Pending::Discard(entry) => {
                let name = entry.path.clone();
                self.act_with_record(
                    "Discard",
                    self.guard_rewrite(move |client, path| {
                        let undo = client.discard_keeping_undo(&entry, path)?;
                        Ok((Some(tr_fmt!("Discarded changes to {name}.", name = name)), undo.map(crate::app::Recorded::Discard)))
                    }),
                )
            }
            Pending::DiscardLines { lines, review } => {
                let name = review.path.clone();
                let count = lines.len();
                self.act_with_record(
                    "Discard lines",
                    self.guard_rewrite(move |client, path| {
                        let undo = client.discard_lines_keeping_undo(&lines, &review, path)?;
                        let message = tr_count("Discarded 1 changed line in {name}.", "Discarded {count} changed lines in {name}.", count)
                            .replace("{name}", &name);
                        Ok((Some(message), undo.map(crate::app::Recorded::Discard)))
                    }),
                )
            }
            Pending::DiscardAll(entries) => self.act(
                "Discard",
                self.guard_rewrite(move |client, path| {
                    for entry in &entries {
                        client.discard(entry, path)?;
                    }
                    Ok(Some(tr_count("Discarded 1 changed file.", "Discarded {count} changed files.", entries.len())))
                }),
            ),
            Pending::DeleteBranch { branch, force } => {
                let name = branch.name.clone();
                self.act_with_record("Delete branch", move |client, path| {
                    let deletion = client.delete_branch_keeping_undo(&branch, force, path)?;
                    let step = nicegit_core::undo::UndoStep::BranchDeletions(vec![deletion]);
                    let entry = crate::app::HistoryEntry { title: "Delete branch".into(), detail: Some(name.clone()), step };
                    Ok((Some(tr_fmt!("Deleted branch {name}.", name = name)), Some(crate::app::Recorded::Step(entry))))
                })
            }
            Pending::SwitchAndDeleteBranch { branch, target, head } => {
                let name = branch.name.clone();
                self.act_with_record("Delete branch", self.guard_rewrite(move |client, path| {
                    let (deletion, stashed) = client.switch_and_delete_branch_keeping_undo(&branch, &target, head.as_deref(), path)?;
                    let step = nicegit_core::undo::UndoStep::BranchDeletions(vec![deletion]);
                    let entry = crate::app::HistoryEntry { title: "Delete branch".into(), detail: Some(name.clone()), step };
                    let message = if stashed {
                        tr_fmt!(
                            "Switched to {target} and deleted branch {name}. Your uncommitted changes were saved in a stash; apply it from Stashes when you need them.",
                            target = target.name,
                            name = name
                        )
                    } else {
                        tr_fmt!("Switched to {target} and deleted branch {name}.", target = target.name, name = name)
                    };
                    Ok((Some(message), Some(crate::app::Recorded::Step(entry))))
                }))
            }
            Pending::DeleteBranches { branches } => {
                let count = branches.len();
                let detail = branches.iter().map(|(branch, _)| branch.name.as_str()).collect::<Vec<_>>().join(", ");
                if let Some(repo) = self.repo_mut() {
                    repo.selected_branches.clear();
                }
                self.act_with_outcome_record("Delete branches", move |client, path| {
                    let report = client.delete_selected_branches_keeping_undo(&branches, path);
                    let deleted = report.deleted.len();
                    let record = (deleted > 0).then(|| {
                        let step = nicegit_core::undo::UndoStep::BranchDeletions(report.deleted.clone());
                        crate::app::Recorded::Step(crate::app::HistoryEntry { title: "Delete branches".into(), detail: Some(detail), step })
                    });
                    let result = match report.failure {
                        None => Ok(Some(tr_count(
                            "Deleted 1 branch. Undo restores them.",
                            "Deleted {count} branches. Undo restores them.",
                            deleted,
                        ))),
                        Some(error) if deleted == 0 => {
                            Err(GitError::failed("delete branches", tr_fmt!("Nothing was deleted. {error}", error = error)))
                        }
                        Some(error) => Err(GitError::failed(
                            "delete branches",
                            tr_count(
                                "Deleted {deleted} of {count} branch before stopping. Undo restores those. {error}",
                                "Deleted {deleted} of {count} branches before stopping. Undo restores those. {error}",
                                count,
                            )
                            .replace("{deleted}", &deleted.to_string())
                            .replace("{error}", &error.to_string()),
                        )),
                    };
                    (result, record)
                });
            }
            Pending::DeleteTag { name, tip } => self.act("Delete tag", move |client, path| {
                client.delete_tag(&name, &tip, path).map(|_| Some(tr_fmt!("Deleted tag {name}.", name = name)))
            }),
            Pending::DropStash(stash) => {
                let name = stash.message.clone();
                self.act_with_record("Delete stash", move |client, path| {
                    let deletion = client.drop_stash_keeping_undo(&stash, path)?;
                    let step = nicegit_core::undo::UndoStep::StashDeletion(deletion);
                    let entry = crate::app::HistoryEntry { title: "Delete stash".into(), detail: Some(name), step };
                    Ok((Some(tr("Deleted the stash.").into()), Some(crate::app::Recorded::Step(entry))))
                })
            }
            Pending::Merge { source, branch, head, style } => {
                let name = source.display_name();
                match style {
                    // A squash leaves HEAD where it is, so there is no merge to undo.
                    MergeStyle::Squash => self.act_squash(
                        name.clone(),
                        self.guard_rewrite(move |client, path| {
                            client
                                .merge(&source, &branch, head.as_deref(), MergeStyle::Squash, path)
                                .map(|_| Some(tr_fmt!("Staged {name}'s changes as a squash. Review and commit them.", name = name)))
                        }),
                    ),
                    MergeStyle::Default | MergeStyle::NoFastForward => self.act_recording_detail(
                        "Merge",
                        "Merge",
                        Some(name.clone()),
                        self.guard_rewrite(move |client, path| {
                            client
                                .merge(&source, &branch, head.as_deref(), style, path)
                                .map(|_| Some(tr_fmt!("Merged {name}.", name = name)))
                        }),
                    ),
                }
            }
            Pending::Rebase { onto, branch, head } => {
                let name = onto.display_name();
                self.act_recording_detail(
                    "Rebase",
                    "Rebase",
                    Some(format!("onto {name}")),
                    self.guard_rewrite(move |client, path| {
                        crate::git_ext::rebase_onto(client, &onto, &branch, head.as_deref(), path)
                            .map(|_| Some(tr_fmt!("Rebased onto {name}.", name = name)))
                    }),
                )
            }
            Pending::CheckOutAndCherryPick { branch, commits } => {
                let Some(path) = self.repo().map(|repo| repo.path.clone()) else { return };
                let name = branch.name.clone();
                self.checkout(branch);
                // A checkout refused just now starts nothing, so there is no cherry-pick to wait for.
                if self.busy.is_some() {
                    self.pending_after_checkout = Some(crate::ui::history::AfterCheckout { path, branch: name, commits });
                }
            }
            Pending::CherryPick { commits, branch, head } => {
                let count = commits.len();
                let record_origin = self.settings.cherry_pick_record_origin;
                self.act_recording_detail(
                    "Cherry-pick",
                    "Cherry-pick",
                    Some(commits_detail(&commits)),
                    self.guard_rewrite(move |client, path| {
                        client.cherry_pick(&commits, head.as_deref(), &branch, record_origin, path).map(|_| {
                            Some(if count == 1 {
                                tr("Cherry-picked the commit.").to_string()
                            } else {
                                tr_fmt!("Cherry-picked {count} commits.", count = count)
                            })
                        })
                    }),
                )
            }
            Pending::Revert { commit, branch, head } => self.act_recording_detail(
                "Revert",
                "Revert",
                Some(short(&commit).to_string()),
                self.guard_rewrite(move |client, path| {
                    crate::git_ext::revert(client, &commit, &branch, head.as_deref(), path).map(|_| Some(tr("Reverted the commit.").into()))
                }),
            ),
            Pending::RevertMany { commits, branch, head } => {
                let count = commits.len();
                self.act_recording_detail(
                    "Revert",
                    "Revert",
                    Some(commits_detail(&commits)),
                    self.guard_rewrite(move |client, path| {
                        client
                            .revert_commits(&commits, head.as_deref(), &branch, path)
                            .map(|_| Some(tr_fmt!("Reverted {count} commits.", count = count)))
                    }),
                )
            }
            Pending::FixupInto { target, subject, branch, head } => {
                let Some(head) = head else { return };
                // Soft mode: Undo moves the branch back to the old commits and keeps the folded
                // changes staged, which is what they were before the fix up. A rebase that stops
                // for a conflict is not recorded, since the rebase is still in progress.
                self.act_recording_mode_detail(
                    "Fix up",
                    "Fix up",
                    Some(subject.clone()),
                    nicegit_core::undo::UndoMode::Soft,
                    self.guard_rewrite(move |client, path| {
                        client.fixup_into(&target, &branch, &head, path)?;
                        Ok(Some(tr_fmt!("Folded the staged changes into “{subject}”.", subject = subject)))
                    }),
                )
            }
            Pending::Abort(operation) => self.act("Abort", move |client, path| {
                client.abort_operation(operation, path).map(|_| Some(tr_fmt!("Aborted the {operation}.", operation = operation.name())))
            }),
            Pending::ResolveConflictsSide { paths, incoming, side_name } => self.act(
                "Resolve conflicts",
                self.guard_rewrite(move |client, repo| {
                    let report = client.resolve_conflicts_side(&paths, incoming, repo)?;
                    let text = resolve_conflicts_notice(&report, &side_name);
                    // Nothing resolved is an error. The app shows the message itself, without a prefix.
                    if report.resolved.is_empty() && !report.failed.is_empty() {
                        Err(GitError::failed("resolve conflicts", text))
                    } else {
                        Ok(Some(text))
                    }
                }),
            ),
            Pending::PushBranch { branch, remote, addresses } => {
                let name = branch.name.clone();
                self.act("Push branch", move |client, path| {
                    client
                        .push_branch(&branch, &remote, &addresses, path)
                        .map(|_| Some(tr_fmt!("Pushed {name} to {remote}.", name = name, remote = remote)))
                })
            }
            Pending::PushTags { remote, tags, addresses } => {
                let summary = tr_count("1 tag", "{count} tags", tags.len());
                self.act("Push tags", move |client, path| {
                    let expected = addresses.get(&remote).map(Vec::as_slice).unwrap_or_default();
                    client
                        .push_tags(&remote, &tags, expected, path)
                        .map(|_| Some(tr_fmt!("Pushed {summary} to {remote}.", summary = summary, remote = remote)))
                })
            }
            Pending::PushBranches { remote, branches, addresses } => self.act("Push branches", move |client, path| {
                let report = client.push_branches(&remote, &branches, &addresses, path)?;
                let text = branch_push_notice(&remote, &report);
                // A refused branch means the push did not do all that was asked, so it is shown as an error.
                if report.rejected.is_empty() {
                    Ok(Some(text))
                } else {
                    Err(GitError::failed("push branches", text))
                }
            }),
            Pending::ForcePush { understood: false, .. } => {}
            Pending::ForcePush { branch, head, upstream, expected_remote_tip, addresses, .. } => {
                self.act("Force push", move |client, path| {
                    // The push reads only these fields, so it runs against what was shown.
                    let snapshot = nicegit_core::Snapshot {
                        current_branch: branch.clone(),
                        head_hash: Some(head),
                        upstream: Some(upstream.clone()),
                        remote_push_addresses: addresses,
                        ..Default::default()
                    };
                    client
                        .force_push(&snapshot, &expected_remote_tip, path)
                        .map(|_| Some(tr_fmt!("Force pushed {branch} to {upstream}.", branch = branch, upstream = upstream)))
                })
            }
            Pending::RestoreFile { path, source, branch, head } => self.act(
                "Restore file",
                self.guard_rewrite(move |client, repo| {
                    client
                        .restore(&path, &source, &branch, head.as_deref(), repo)
                        .map(|_| Some(tr_fmt!("Restored {path}. Review and commit the staged change.", path = path)))
                }),
            ),
            Pending::RestoreFromStash { path, stash, untracked, branch, head } => {
                let reference = stash.reference.clone();
                self.act(
                    "Restore file",
                    self.guard_rewrite(move |client, repo| {
                        client
                            .restore_from_stash(&path, &stash, untracked, &branch, head.as_deref(), repo)
                            .map(|_| Some(tr_fmt!("Restored {path} from {reference}.", path = path, reference = reference)))
                    }),
                )
            }
            Pending::DeleteRemoteTag { tag, tip, remote, addresses } => self.act("Delete remote tag", move |client, path| {
                let expected = addresses.get(&remote).map(Vec::as_slice).unwrap_or_default();
                client
                    .delete_remote_tag(&tag, &remote, &tip, expected, path)
                    .map(|_| Some(tr_fmt!("Deleted {tag} from {remote}.", tag = tag, remote = remote)))
            }),
            Pending::DeleteRemoteBranch { remote, branch, tip, addresses } => self.act("Delete remote branch", move |client, path| {
                let expected = addresses.get(&remote).map(Vec::as_slice).unwrap_or_default();
                client
                    .delete_remote_branch(&remote, &branch, &tip, expected, path)
                    .map(|_| Some(tr_fmt!("Deleted {branch} from {remote}.", branch = branch, remote = remote)))
            }),
            Pending::RunCustomAction { name, program, arguments, show_output, branch, head } => {
                self.run_custom_action(name, program, arguments, show_output, branch, head)
            }
            Pending::ShowAllFolders => self.act("Show all folders", |client, path| {
                client.show_all_folders(path).map(|_| Some(tr("Checked out every folder.").into()))
            }),
            Pending::PopStash(stash) => self.act(
                &format!("Pop {}", stash.reference),
                self.guard_rewrite(move |client, path| {
                    client.pop_stash(&stash, path).map(|_| Some(tr("Applied and deleted the stash.").into()))
                }),
            ),
            Pending::ReplaceWorkspace { name, repositories } => self.store_workspace(name, repositories),
            Pending::DeleteWorkspace { name } => self.delete_workspace(&name),
            Pending::ForgetRecent { paths } => self.forget_recent_paths(&paths),
            Pending::Undo => self.undo(),
            Pending::Redo => self.redo(),
            Pending::UndoCommit { branch, head } => {
                self.act_recording_detail("Undo commit", "Undo commit", Some(short(&head).to_string()), move |client, path| {
                    client.undo_last_commit(&branch, &head, path).map(|_| Some(tr("Undid the last commit. Its changes are staged.").into()))
                })
            }
        }
    }

    /// Makes the repository the New repository dialog describes, then opens it. Nothing opens
    /// when Git refuses, and a missing identity notice opens the repository it was made in, so
    /// its Set identity button acts on that repository.
    fn create_new_repository(&mut self, folder: String, branch: String, readme: bool, first_commit: bool) {
        if self.busy.is_some() || self.has_unsaved_editor() {
            return;
        }
        let path = std::path::PathBuf::from(folder.trim());
        let options = nicegit_core::NewRepository { initial_branch: branch.trim().to_string(), readme, first_commit };
        match nicegit_core::GitClient::new().create_repository(&path, &options) {
            Ok(()) => {
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                self.open(path);
                self.notify(tr_fmt!("Created repository {name}.", name = name), false);
            }
            Err(error) if crate::app::needs_identity(&error.to_string()) => {
                self.open(path);
                self.notice = Some(crate::app::Notice {
                    text: tr("The repository was created, but Git needs your name and email before it can make the first commit.").into(),
                    is_error: true,
                    action: Some(crate::app::NoticeAction::SetIdentity),
                    detail: Some(error.to_string()),
                });
            }
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    pub fn run_input(&mut self, kind: InputKind, value: String, second: String) {
        match kind {
            InputKind::CreateBranch { branch, head } => self.act(
                "Create branch",
                self.guard_rewrite(move |client, path| {
                    client
                        .create_branch(&value, &branch, head.as_deref(), path)
                        .map(|_| Some(tr_fmt!("Created and switched to {branch}.", branch = value.trim())))
                }),
            ),
            InputKind::CreateBranchFrom(source) => self.act("Create branch", move |client, path| {
                client.create_branch_from(&value, &source, path).map(|_| Some(tr_fmt!("Created branch {branch}.", branch = value.trim())))
            }),
            InputKind::BranchFromStash { stash, branch, head } => self.act(
                "Create branch from stash",
                self.guard_rewrite(move |client, path| {
                    client
                        .branch_from_stash(&value, &stash, &branch, head.as_deref(), path)
                        .map(|_| Some(tr_fmt!("Created {branch} from the stash and switched to it.", branch = value.trim())))
                }),
            ),
            InputKind::RenameBranch(branch) => {
                self.act("Rename branch", move |client, path| client.rename_branch(&branch, &value, path).map(|_| None))
            }
            InputKind::CreateTag { target, annotated, sign, push, push_addresses, .. } => self.act("Create tag", move |client, path| {
                let name = value.trim().to_string();
                let message = annotated.then_some(second.as_str());
                let signed = annotated && sign;
                client.create_tag(&value, &target, message, signed, path)?;
                let created = if signed { tr("signed tag") } else { tr("tag") };
                let Some(remote) = push else {
                    return Ok(Some(tr_fmt!("Created {created} {name}.", created = created, name = name)));
                };
                // The tag exists now, so a failed push leaves it in place and says so.
                let addresses = push_addresses.get(&remote).map(Vec::as_slice).unwrap_or_default();
                let pushed = client.tag_tip(&name, path).and_then(|tip| client.push_tag(&name, &remote, &tip, addresses, path));
                match pushed {
                    Ok(()) => Ok(Some(tr_fmt!(
                        "Created {created} {name} and pushed it to {remote}.",
                        created = created,
                        name = name,
                        remote = remote
                    ))),
                    Err(error) => {
                        let reason = match error {
                            GitError::CommandFailed { message, .. } => message,
                            other => other.to_string(),
                        };
                        Err(GitError::failed(
                            "create tag",
                            tr_fmt!(
                                "Created {created} {name}, but could not push it to {remote}: {reason}",
                                created = created,
                                name = name,
                                remote = remote,
                                reason = reason
                            ),
                        ))
                    }
                }
            }),
            InputKind::SaveWorkspace { repositories } => self.save_workspace(value.trim().to_string(), repositories),
            InputKind::SaveStash => {
                let options = if self.settings.stash_staged_only {
                    StashOptions { keep_index: false, include_untracked: false, staged_only: true }
                } else {
                    StashOptions {
                        keep_index: self.settings.stash_keep_index,
                        include_untracked: self.settings.stash_include_untracked,
                        staged_only: false,
                    }
                };
                self.act("Stash", move |client, path| {
                    client.save_stash(&value, options, path).map(|_| Some(tr("Saved your changes in a stash.").into()))
                })
            }
            InputKind::StashLines { lines, review } => {
                let name = review.path.clone();
                self.act("Stash lines", move |client, path| {
                    client
                        .stash_lines(&value, &lines, &review, path)
                        .map(|_| Some(tr_fmt!("Stashed the selected lines of {name}.", name = name)))
                })
            }
            InputKind::RenameStash(stash) => self.act("Rename stash", move |client, path| {
                client.rename_stash(&stash, &value, path).map(|()| Some(tr("Renamed the stash. It is at the top of the list.").into()))
            }),
            InputKind::Clone(_, choices) => {
                let destination = std::path::PathBuf::from(second.trim());
                let source = value.trim().to_string();
                if destination.as_os_str().is_empty() {
                    self.notify(tr("Choose a destination folder."), true);
                    return;
                }
                let options = match choices.options() {
                    Ok(options) => options,
                    Err(problem) => {
                        self.notify(problem, true);
                        return;
                    }
                };
                if self.busy.is_some() {
                    return;
                }
                self.busy = Some("Clone".into());
                let context = self.worker.context.clone();
                let task = crate::tools::Task::spawn(&context, move || {
                    nicegit_core::GitClient::new().clone_repository_with_options(&source, &destination, &options).map(|_| destination)
                });
                self.pending_clone = Some(task);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{default_push_remote, push_branches_confirmation, push_tags_confirmation, repository_folder_name, CloneDestination};

    #[test]
    fn the_push_tags_confirmation_lists_at_most_twenty_names_and_the_skipped_ones() {
        let missing: Vec<(String, String)> = (0..23).map(|n| (format!("v{n}"), "a".repeat(40))).collect();
        let (title, message) = push_tags_confirmation("origin", &missing, &[]);
        assert_eq!(title, "Push 23 tags to origin?");
        assert!(message.contains("\n• v19\n") && !message.contains("• v20"), "{message}");
        assert!(message.ends_with("…and 3 more"), "{message}");
        assert!(!message.contains("Skipped"));

        let one = [("v1".to_string(), "b".repeat(40))];
        let conflicting = vec!["old".to_string()];
        let (title, message) = push_tags_confirmation("origin", &one, &conflicting);
        assert_eq!(title, "Push 1 tag to origin?");
        assert!(message.ends_with("Skipped, because origin has a different tag with the same name: old."), "{message}");
    }

    #[test]
    fn the_push_branches_confirmation_lists_each_branch_with_its_short_tip() {
        let branches = vec![("main".to_string(), "a".repeat(40)), ("feature/x".to_string(), "b".repeat(40))];
        let (title, message) = push_branches_confirmation("origin", &branches);
        assert_eq!(title, "Push 2 branches to origin?");
        assert!(message.contains("fast-forwarded, never forced"), "{message}");
        assert!(message.contains("Tags are not pushed."), "{message}");
        let short = nicegit_core::models::short(&"b".repeat(40)).to_string();
        assert!(message.ends_with(&format!("\n• feature/x ({short})")), "{message}");
        assert!(message.contains("\n• main ("), "{message}");

        let one = [("main".to_string(), "c".repeat(40))];
        assert_eq!(push_branches_confirmation("origin", &one).0, "Push 1 branch to origin?");
    }

    #[test]
    fn a_new_tag_is_pushed_to_the_upstream_remote_then_origin_then_the_first() {
        let remotes = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let both = remotes(&["fork", "origin"]);
        assert_eq!(default_push_remote(&both, Some("fork/main")).as_deref(), Some("fork"));
        assert_eq!(default_push_remote(&both, None).as_deref(), Some("origin"));
        assert_eq!(default_push_remote(&remotes(&["fork", "upstream"]), None).as_deref(), Some("fork"));
        // Remote names can contain slashes; the longest one that prefixes the upstream wins.
        let nested = remotes(&["team", "team/fork"]);
        assert_eq!(default_push_remote(&nested, Some("team/fork/main")).as_deref(), Some("team/fork"));
        assert_eq!(default_push_remote(&remotes(&["origin"]), Some("originals/main")).as_deref(), Some("origin"));
        assert_eq!(default_push_remote(&[], None), None);
    }

    #[test]
    fn repository_folder_name_is_the_last_path_segment_without_git() {
        assert_eq!(repository_folder_name("https://github.com/acme/app.git"), "app");
        assert_eq!(repository_folder_name("https://host/acme/.."), "repository");
        assert_eq!(repository_folder_name("."), "repository");
        assert_eq!(repository_folder_name("git@github.com:acme/app.git"), "app");
        assert_eq!(repository_folder_name("https://host/path/app/"), "app");
        assert_eq!(repository_folder_name("ssh://git@host:22/acme/app"), "app");
        assert_eq!(repository_folder_name("/local/path/repo"), "repo");
        assert_eq!(repository_folder_name("  https://github.com/acme/app  "), "app");
        // A Windows path uses backslashes, and a drive's colon is not a separator.
        assert_eq!(repository_folder_name(r"C:\repos\x"), "x");
        assert_eq!(repository_folder_name(""), "repository");
        assert_eq!(repository_folder_name(".git"), "repository");
    }

    #[test]
    fn clone_folder_destination_follows_the_address_until_the_person_edits_it() {
        let folder = std::path::Path::new("/work/clones");
        // Joined as the app joins them, so the separator is right on every platform.
        let inside = |name: &str| folder.join(name).display().to_string();
        let mut state = CloneDestination::default();
        let mut destination = String::new();
        state.follow(folder, "https://github.com/acme/app.git", &mut destination);
        assert_eq!(destination, inside("app"));
        state.follow(folder, "https://github.com/acme/tool", &mut destination);
        assert_eq!(destination, inside("tool"), "still automatic, so it follows the address");
        state.follow(folder, "", &mut destination);
        assert_eq!(destination, "", "an empty address leaves no automatic destination");

        state.follow(folder, "https://github.com/acme/app.git", &mut destination);
        destination.push_str("-copy");
        state.by_hand = true;
        state.follow(folder, "https://github.com/acme/other.git", &mut destination);
        assert_eq!(destination, format!("{}-copy", inside("app")), "an edited destination is not overwritten");
    }
}
