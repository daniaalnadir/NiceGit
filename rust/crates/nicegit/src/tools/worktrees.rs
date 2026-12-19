#![allow(dead_code)]
//! Linked worktrees: listing them with their live state, opening, locking, moving and removing
//! them, repairing their links, forgetting missing ones, and creating new ones.

use crate::i18n::{tr, tr_count, tr_fmt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::snapshots::DEFAULT_MAX_FILE_BYTES;
use nicegit_core::{Branch, GitClient, GitError, Snapshot, Worktree, WorktreeSummary};

use crate::theme;
use crate::tools::{query, widgets, Ctx, Task, ToolWindow};

/// Which way a new worktree is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreateMode {
    Existing,
    NewBranch,
    Detached,
}

/// A local branch picked for a new worktree, with the tip that was shown when it was picked.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BranchChoice {
    name: String,
    tip: String,
}

/// The commit a new branch or detached worktree starts from: its label and full object ID.
#[derive(Clone, Debug, PartialEq, Eq)]
struct StartChoice {
    label: String,
    id: String,
}

/// An inline form open on one worktree card.
enum Editing {
    Lock { path: String, reason: String },
    Move { path: String, parent: String, name: String },
}

/// A removal being confirmed. `shown` is the state the confirmation displays, captured from the
/// first summary read for the worktree: its status fingerprint and changed path count.
struct Removal {
    path: String,
    shown: Option<(String, usize)>,
    delete_branch: bool,
}

/// What happens to a removed worktree's branch.
enum BranchPlan {
    None,
    Keep(String),
    Delete(Branch),
}

/// A button press on one worktree card, handled once the card is drawn.
enum WorktreeAction {
    Open(String),
    Copy(String),
    Reveal(String),
    StartLock(String),
    StartMove(String),
    Unlock(String),
    SubmitLock {
        path: String,
        reason: String,
    },
    SubmitMove {
        path: String,
        destination: PathBuf,
    },
    CancelEditing,
    AskRemove(String),
    CancelRemove,
    /// `fingerprint` is set for a dirty worktree, which is saved as a snapshot before it is removed.
    ConfirmRemove {
        path: String,
        fingerprint: Option<String>,
        branch: BranchPlan,
    },
}

/// What a card needs from the window: the live summary and the state of the open forms.
struct CardContext<'a> {
    idle: bool,
    snapshot: &'a Snapshot,
    summary: Option<&'a WorktreeSummary>,
    editing: &'a mut Option<Editing>,
    removal: &'a mut Option<Removal>,
}

/// Lists the repository's linked worktrees and creates new ones. Every change is confirmed
/// against the state shown when it was chosen.
pub struct WorktreesWindow {
    /// Set when a removal starts; the list drops the confirmation once the worktree is gone.
    removing: Option<String>,
    removal: Option<Removal>,
    editing: Option<Editing>,
    mode: CreateMode,
    /// The existing branch picked for a new worktree.
    choice: Option<BranchChoice>,
    /// The branch tip read right after the folder dialog closed, and the choice it was read for.
    tip_check: Option<(BranchChoice, Task<nicegit_core::Result<String>>)>,
    new_name: String,
    start: Option<StartChoice>,
    commit: String,
    commit_prefilled: bool,
    /// The folder that will contain the new worktree, typed or chosen with the folder dialog.
    parent: String,
    parent_prefilled: bool,
    folder_name: String,
    /// The live worktree summaries being read, the last good list, and whether a read is wanted.
    summaries: Option<Task<nicegit_core::Result<Vec<WorktreeSummary>>>>,
    summaries_list: Vec<WorktreeSummary>,
    summaries_wanted: bool,
    summaries_error: Option<String>,
}

impl WorktreesWindow {
    pub fn new() -> Self {
        Self {
            removing: None,
            removal: None,
            editing: None,
            mode: CreateMode::Existing,
            choice: None,
            tip_check: None,
            new_name: String::new(),
            start: None,
            commit: String::new(),
            commit_prefilled: false,
            parent: String::new(),
            parent_prefilled: false,
            folder_name: String::new(),
            summaries: None,
            summaries_list: Vec::new(),
            summaries_wanted: true,
            summaries_error: None,
        }
    }

    /// Opens with `branch` already chosen for a new worktree, as its context menu does.
    pub fn for_branch(name: String, tip: String) -> Self {
        let folder_name = name.replace('/', "-");
        Self { choice: Some(BranchChoice { name, tip }), folder_name, ..Self::new() }
    }

    /// Opens in New branch mode with `start` (a full commit ID, shown as `start_label`) preselected.
    pub fn for_new_branch(start: String, start_label: String) -> Self {
        Self { mode: CreateMode::NewBranch, start: Some(StartChoice { label: start_label, id: start }), ..Self::new() }
    }

    /// Opens with the removal confirmation of the worktree at `path` showing.
    pub fn confirming_removal(path: String) -> Self {
        Self { removal: Some(Removal { path, shown: None, delete_branch: false }), ..Self::new() }
    }

    fn parent_folder(&self) -> Option<PathBuf> {
        let text = self.parent.trim();
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    /// Starts a read of every worktree's status when one is wanted and none is running, and keeps
    /// the last good list. Never blocks.
    fn poll_summaries(&mut self, ctx: &egui::Context, repo: &Path) {
        if let Some(task) = self.summaries.as_mut() {
            if let Some(result) = task.get().cloned() {
                self.summaries = None;
                match result {
                    Ok(list) => {
                        self.summaries_list = list;
                        self.summaries_error = None;
                    }
                    Err(error) => self.summaries_error = Some(error.to_string()),
                }
            }
        }
        if self.summaries.is_none() && self.summaries_wanted {
            self.summaries_wanted = false;
            self.summaries = Some(query(ctx, repo, |client, dir| client.worktree_summaries(dir)));
        }
    }

    fn top_row(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let idle = cx.idle;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icon::ARROW_CLOCKWISE, tr("Refresh"), true).clicked() {
                    self.summaries_wanted = true;
                }
                if ui.button(format!("{}  {}", icon::ROBOT, tr("Start an agent…"))).clicked() {
                    cx.open(Box::new(super::agents::AgentsWindow::new()));
                }
                if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::WRENCH, tr("Repair links")))).clicked() {
                    cx.act(tr("Repair worktree links"), |client, dir| {
                        client.repair_worktrees(dir)?;
                        Ok(Some(tr("Repaired the worktree links.").to_string()))
                    });
                }
            });
        });
    }

    fn worktree_list(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let snapshot: &Snapshot = cx.snapshot;
        let idle = cx.idle;
        let missing = snapshot.worktrees.iter().filter(|worktree| worktree.is_prunable).count();

        // The confirmation shows the state its worktree had when the first summary arrived.
        if let Some(removal) = self.removal.as_mut() {
            if removal.shown.is_none() {
                if let Some(summary) = self.summaries_list.iter().find(|summary| summary.path == removal.path) {
                    removal.shown = Some((summary.status_fingerprint.clone(), summary.changed_paths));
                }
            }
        }

        crate::ui::section_heading(ui, tr("Worktrees"));
        if let Some(error) = &self.summaries_error {
            widgets::callout(ui, &tr_fmt!("Could not read the worktrees: {error}", error = error), true);
            ui.add_space(6.0);
        }
        if snapshot.worktrees.is_empty() {
            widgets::empty_state(ui, icon::FOLDER, tr("No worktrees were listed for this repository."));
        }
        let summaries = &self.summaries_list;
        let mut actions = Vec::new();
        for (index, worktree) in snapshot.worktrees.iter().enumerate() {
            let card = CardContext {
                idle,
                snapshot,
                summary: summaries.iter().find(|summary| summary.path == worktree.path),
                editing: &mut self.editing,
                removal: &mut self.removal,
            };
            if let Some(action) = worktree_card(ui, card, index == 0, worktree) {
                actions.push(action);
            }
            ui.add_space(6.0);
        }
        for action in actions {
            match action {
                WorktreeAction::Open(path) => cx.open_repository(PathBuf::from(path)),
                WorktreeAction::Copy(path) => ui.ctx().copy_text(path),
                WorktreeAction::Reveal(path) => crate::ui::changes::reveal(Path::new(&path)),
                WorktreeAction::StartLock(path) => {
                    self.removal = None;
                    self.editing = Some(Editing::Lock { path, reason: String::new() });
                }
                WorktreeAction::StartMove(path) => {
                    self.removal = None;
                    let name =
                        snapshot.worktrees.iter().find(|worktree| worktree.path == path).map(Worktree::folder_name).unwrap_or_default();
                    self.editing = Some(Editing::Move { path, parent: String::new(), name });
                }
                WorktreeAction::Unlock(path) => cx.act(tr("Unlock the worktree"), move |client, dir| {
                    client.unlock_worktree(&path, dir)?;
                    Ok(Some(tr("Unlocked the worktree.").to_string()))
                }),
                WorktreeAction::SubmitLock { path, reason } => {
                    self.editing = None;
                    cx.act(tr("Lock the worktree"), move |client, dir| {
                        client.lock_worktree(&path, &reason, dir)?;
                        Ok(Some(tr("Locked the worktree.").to_string()))
                    });
                }
                WorktreeAction::SubmitMove { path, destination } => {
                    self.editing = None;
                    cx.act(tr("Move the worktree"), move |client, dir| {
                        if let Some(parent) = destination.parent() {
                            std::fs::create_dir_all(parent).map_err(|error| GitError::failed("worktree move", error.to_string()))?;
                        }
                        client.move_worktree(&path, &destination, dir)?;
                        Ok(Some(tr_fmt!("Moved the worktree to {path}.", path = destination.display())))
                    });
                }
                WorktreeAction::CancelEditing => self.editing = None,
                WorktreeAction::AskRemove(path) => {
                    self.editing = None;
                    self.removal = Some(Removal { path, shown: None, delete_branch: false });
                }
                WorktreeAction::CancelRemove => self.removal = None,
                WorktreeAction::ConfirmRemove { path, fingerprint, branch } => {
                    self.removing = Some(path.clone());
                    cx.act(tr_fmt!("Remove worktree {path}", path = path), move |client, dir| {
                        let saved = match &fingerprint {
                            Some(fingerprint) => client.force_remove_worktree(&path, fingerprint, DEFAULT_MAX_FILE_BYTES, dir)?.is_some(),
                            None => {
                                client.remove_worktree(&path, dir)?;
                                false
                            }
                        };
                        let mut text = if saved {
                            tr("Removed the worktree and saved its files as a snapshot.").to_string()
                        } else {
                            tr("Removed the worktree.").to_string()
                        };
                        match branch {
                            BranchPlan::None => {}
                            BranchPlan::Keep(_) => text = format!("{text} {}", tr("Its branch was kept.")),
                            BranchPlan::Delete(branch) => match client.delete_branch(&branch, false, dir) {
                                Ok(()) => text = format!("{text} {}", tr_fmt!("Deleted the branch {name}.", name = branch.name)),
                                Err(error) => {
                                    text = format!(
                                        "{text} {}",
                                        tr_fmt!("The branch {name} was kept: {error}.", name = branch.name, error = error)
                                    )
                                }
                            },
                        }
                        Ok(Some(text))
                    });
                }
            }
        }

        if missing > 0 {
            ui.add_space(6.0);
            let text = if missing == 1 {
                tr("A worktree folder no longer exists on disk. Forget it to remove it from Git's list.").to_string()
            } else {
                tr_fmt!("{count} worktree folders no longer exist on disk. Forget them to remove them from Git's list.", count = missing)
            };
            widgets::callout(ui, &text, true);
            ui.add_space(4.0);
            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::BROOM, tr("Forget missing worktrees")))).clicked() {
                cx.act(tr("Forget missing worktrees"), |client, dir| {
                    client.prune_worktrees(dir)?;
                    Ok(Some(tr("Forgot the missing worktrees.").to_string()))
                });
            }
        }
    }

    fn create_section(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let c = theme::of(ui);
        if !self.parent_prefilled {
            // Prefilled once, so a parent the person clears stays cleared.
            self.parent_prefilled = true;
            if self.parent.trim().is_empty() {
                if let (Some(parent), Some(name)) = (cx.repo.parent(), cx.repo.file_name()) {
                    self.parent = parent.join(format!("{}.worktrees", name.to_string_lossy())).display().to_string();
                }
            }
        }

        crate::ui::section_heading(ui, tr("Create a worktree"));
        ui.label(
            RichText::new(tr("Check a local branch out in its own folder, so you can work on it without switching this checkout."))
                .color(c.muted),
        );
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.mode, CreateMode::Existing, tr("Existing branch"));
            ui.selectable_value(&mut self.mode, CreateMode::NewBranch, tr("New branch"));
            ui.selectable_value(&mut self.mode, CreateMode::Detached, tr("Detached at a commit"));
        });
        ui.add_space(8.0);

        match self.mode {
            CreateMode::Existing => self.existing_form(ui, cx),
            CreateMode::NewBranch => self.new_branch_form(ui, cx),
            CreateMode::Detached => self.detached_form(ui, cx),
        }
    }

    /// Check out an existing local branch in a new folder.
    fn existing_form(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let snapshot: &Snapshot = cx.snapshot;
        let idle = cx.idle;
        let c = theme::of(ui);

        // A branch already checked out elsewhere cannot back another worktree.
        let in_use = GitClient::branches_in_other_worktrees(snapshot);
        let candidates: Vec<_> = snapshot
            .branches
            .iter()
            .filter(|branch| !branch.is_remote && !branch.is_current && !branch.is_detached() && !in_use.contains(&branch.name))
            .collect();
        // A branch that stopped being a candidate is dropped; one that only moved is kept, and the
        // action refuses it when its shown tip no longer matches.
        if let Some(choice) = &self.choice {
            if !candidates.iter().any(|branch| branch.name == choice.name) {
                self.choice = None;
            }
        }
        if candidates.is_empty() {
            ui.label(RichText::new(tr("Every local branch is already checked out. Create a branch first.")).color(c.muted));
            return;
        }

        let mut picked: Option<BranchChoice> = None;
        egui::Grid::new("worktree_create_form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Branch"));
            ui.add_enabled_ui(idle, |ui| {
                egui::ComboBox::from_id_salt("worktree_branch")
                    .selected_text(self.choice.as_ref().map(|choice| choice.name.as_str()).unwrap_or(tr("Choose a branch")))
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        for branch in &candidates {
                            let selected = self.choice.as_ref().is_some_and(|choice| choice.name == branch.name);
                            if ui.selectable_label(selected, &branch.name).clicked() {
                                picked = Some(BranchChoice { name: branch.name.clone(), tip: branch.tip.clone() });
                            }
                        }
                    });
            });
            ui.end_row();

            parent_row(ui, self, idle);
            ui.end_row();

            ui.label(tr("Folder name"));
            let hint = self.choice.as_ref().map(|choice| folder_for(&choice.name)).unwrap_or_else(|| tr("feature-branch").to_string());
            labeled_field(ui, idle, &mut self.folder_name, hint, 320.0, tr("Folder name"));
            ui.end_row();
        });
        if let Some(choice) = picked {
            self.choice = Some(choice);
            self.tip_check = None;
        }

        let default_folder = self.choice.as_ref().map(|choice| folder_for(&choice.name));
        let folder = effective_folder(&self.folder_name, default_folder);
        let ready = self.choice.is_some();
        let choice = self.choice.clone();
        self.create_footer(ui, cx, ready, folder, move |cx, destination| {
            if let Some(BranchChoice { name, tip }) = choice {
                cx.act(tr_fmt!("Create worktree for {name}", name = name), move |client, dir| {
                    client.create_worktree(&name, &tip, &destination, dir)?;
                    Ok(Some(tr_fmt!("Created a worktree for {name} at {path}.", name = name, path = destination.display())))
                });
            }
        });
    }

    /// Create a new branch from a commit, in a new folder.
    fn new_branch_form(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let snapshot: &Snapshot = cx.snapshot;
        let idle = cx.idle;
        if self.start.is_none() {
            self.start = snapshot.head_hash.as_ref().map(|head| head_start(head));
        }

        let mut picked: Option<StartChoice> = None;
        egui::Grid::new("worktree_new_branch_form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Branch name"));
            labeled_field(ui, idle, &mut self.new_name, tr("feature-branch").to_string(), 320.0, tr("Branch name"));
            ui.end_row();

            ui.label(tr("Start from"));
            ui.add_enabled_ui(idle, |ui| {
                let selected = self.start.as_ref().map(|start| start.label.clone()).unwrap_or_else(|| tr("Choose a commit").to_string());
                egui::ComboBox::from_id_salt("worktree_start").selected_text(selected).width(320.0).show_ui(ui, |ui| {
                    if let Some(head) = snapshot.head_hash.as_ref() {
                        let start = head_start(head);
                        let is_selected = self.start.as_ref().is_some_and(|current| current.id == start.id);
                        if ui.selectable_label(is_selected, &start.label).clicked() {
                            picked = Some(start);
                        }
                    }
                    // Local branches first, then remote ones; each group keeps the listing's order.
                    let mut ordered: Vec<&Branch> = snapshot.branches.iter().filter(|branch| !branch.is_detached()).collect();
                    ordered.sort_by_key(|branch| branch.is_remote);
                    for branch in ordered {
                        let start = StartChoice { label: branch.display_name(), id: branch.tip.clone() };
                        let is_selected = self.start.as_ref().is_some_and(|current| current.id == start.id && current.label == start.label);
                        if ui.selectable_label(is_selected, &start.label).clicked() {
                            picked = Some(start);
                        }
                    }
                });
            });
            ui.end_row();

            parent_row(ui, self, idle);
            ui.end_row();

            ui.label(tr("Folder name"));
            let hint = if self.new_name.trim().is_empty() { tr("feature-branch").to_string() } else { folder_for(self.new_name.trim()) };
            labeled_field(ui, idle, &mut self.folder_name, hint, 320.0, tr("Folder name"));
            ui.end_row();
        });
        if let Some(start) = picked {
            self.start = Some(start);
        }

        let name = self.new_name.trim().to_string();
        let default_folder = (!name.is_empty()).then(|| folder_for(&name));
        let folder = effective_folder(&self.folder_name, default_folder);
        let start = self.start.clone();
        let ready = !name.is_empty() && !name.starts_with('-') && start.is_some();
        self.create_footer(ui, cx, ready, folder, move |cx, destination| {
            if let Some(StartChoice { id, .. }) = start {
                cx.act(tr_fmt!("Create worktree for {name}", name = name), move |client, dir| {
                    client.create_worktree_with_new_branch(&name, &id, &destination, dir)?;
                    Ok(Some(tr_fmt!("Created a worktree for {name} at {path}.", name = name, path = destination.display())))
                });
            }
        });
    }

    /// Check out a commit with no branch, in a new folder.
    fn detached_form(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let idle = cx.idle;
        if !self.commit_prefilled {
            self.commit_prefilled = true;
            if self.commit.trim().is_empty() {
                if let Some(head) = cx.snapshot.head_hash.as_ref() {
                    self.commit = short_hash(head, 7);
                }
            }
        }

        egui::Grid::new("worktree_detached_form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Commit"));
            labeled_field(ui, idle, &mut self.commit, tr("A commit ID or branch").to_string(), 320.0, tr("Commit"));
            ui.end_row();

            parent_row(ui, self, idle);
            ui.end_row();

            ui.label(tr("Folder name"));
            let commit = self.commit.trim().to_string();
            let hint = folder_for(&format!("detached-{}", short_hash(&commit, 7)));
            labeled_field(ui, idle, &mut self.folder_name, hint, 320.0, tr("Folder name"));
            ui.end_row();
        });

        let commit = self.commit.trim().to_string();
        let default_folder = (!commit.is_empty()).then(|| folder_for(&format!("detached-{}", short_hash(&commit, 7))));
        let folder = effective_folder(&self.folder_name, default_folder);
        let ready = !commit.is_empty() && !commit.starts_with('-');
        self.create_footer(ui, cx, ready, folder, move |cx, destination| {
            cx.act(tr("Create a detached worktree"), move |client, dir| {
                client.create_detached_worktree(&commit, &destination, dir)?;
                Ok(Some(tr_fmt!("Created a detached worktree at {path}.", path = destination.display())))
            });
        });
    }

    /// Shows where the worktree will be created, and the Create button. `create` runs with the
    /// destination when the button is clicked and the form is ready.
    fn create_footer(&mut self, ui: &mut Ui, cx: &mut Ctx, ready: bool, folder: Option<String>, create: impl FnOnce(&mut Ctx, PathBuf)) {
        let c = theme::of(ui);
        let destination = match (self.parent_folder(), folder) {
            (Some(parent), Some(folder)) => Some(parent.join(folder)),
            _ => None,
        };
        if let Some(destination) = &destination {
            ui.add_space(4.0);
            ui.label(RichText::new(tr_fmt!("Creates {path}", path = destination.display())).small().color(c.muted));
        }

        ui.add_space(8.0);
        let checking = self.tip_check.is_some();
        let enabled = cx.idle && !checking && ready && destination.is_some();
        let clicked = ui
            .horizontal(|ui| {
                if checking {
                    widgets::loading(ui, tr("Checking the branch"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    widgets::primary_button(ui, &format!("{}  {}", icon::PLUS, tr("Create worktree")), enabled).clicked()
                })
                .inner
            })
            .inner;
        if clicked {
            if let Some(destination) = destination {
                create(cx, destination);
            }
        }
    }

    /// Compares the branch tip read after the folder dialog with the tip that was shown.
    fn check_tip(&mut self, cx: &mut Ctx) {
        let Some((choice, mut task)) = self.tip_check.take() else { return };
        let Some(result) = task.get().cloned() else {
            self.tip_check = Some((choice, task));
            return;
        };
        match result {
            Ok(tip) if tip == choice.tip => {}
            Ok(_) => {
                self.choice = None;
                cx.notice(tr_fmt!("{name} moved after it was selected. Choose it again and review it.", name = choice.name), true);
            }
            Err(error) => {
                self.choice = None;
                cx.notice(tr_fmt!("Could not read {name}: {error}", name = choice.name, error = error), true);
            }
        }
    }
}

impl Default for WorktreesWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolWindow for WorktreesWindow {
    fn id(&self) -> String {
        "worktrees".to_string()
    }

    fn title(&self) -> String {
        tr("Worktrees").to_string()
    }

    fn default_size(&self) -> egui::Vec2 {
        egui::vec2(952.0, 600.0)
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        self.check_tip(cx);
        self.poll_summaries(ui.ctx(), cx.repo);
        let c = theme::of(ui);
        ui.label(
            RichText::new(tr("A linked worktree checks out another branch in its own folder and shares this repository's history."))
                .color(c.muted),
        );
        if !cx.idle {
            ui.add_space(4.0);
            widgets::loading(ui, tr("An action is running. Controls return when it finishes."));
        }
        ui.add_space(6.0);
        self.top_row(ui, cx);
        crate::ui::windows::sections(ui, [(icon::FOLDERS, tr("Worktrees")), (icon::PLUS, tr("Create a worktree"))], |ui, anchors| {
            anchors.mark(ui, 0);
            self.worktree_list(ui, cx);
            anchors.mark(ui, 1);
            self.create_section(ui, cx);
        });
    }

    fn repository_changed(&mut self, snapshot: &Snapshot) {
        self.summaries_wanted = true;
        if let Some(path) = self.removing.clone() {
            if !snapshot.worktrees.iter().any(|worktree| worktree.path == path) {
                self.removing = None;
                self.removal = None;
            }
        }
    }
}

/// The parent folder row of the create forms.
fn parent_row(ui: &mut Ui, window: &mut WorktreesWindow, idle: bool) {
    ui.label(tr("Parent folder"));
    ui.horizontal(|ui| {
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::FOLDER_OPEN, tr("Choose folder")))).clicked() {
            if let Some(folder) = crate::file_dialog::pick_folder(tr("Choose where the new worktree folder goes")) {
                window.parent = folder.display().to_string();
            }
        }
        labeled_field(ui, idle, &mut window.parent, tr("Type a path or choose a folder").to_string(), 260.0, tr("Parent folder"));
    });
}

/// A single-line text field with an accessible label, enabled while no action runs.
fn labeled_field(ui: &mut Ui, enabled: bool, text: &mut String, hint: String, width: f32, label: &'static str) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::TextEdit::singleline(text).hint_text(hint).desired_width(width));
    response.widget_info(move || egui::WidgetInfo::labeled(egui::Role::TextInput, true, label));
    response
}

/// One worktree's card: its folder, branch, live status, badges, and actions.
fn worktree_card(ui: &mut Ui, cx: CardContext, is_main: bool, worktree: &Worktree) -> Option<WorktreeAction> {
    let c = theme::of(ui);
    let CardContext { idle, snapshot, summary, editing, removal } = cx;
    let is_current = worktree.path == snapshot.root_path;
    let name = worktree.folder_name();
    let removable = !is_main && !is_current && !worktree.is_prunable && !worktree.is_locked;
    let mut action = None;
    egui::Frame::new()
        .fill(c.card_bg)
        .stroke(egui::Stroke::new(1.0, c.border))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icon::FOLDER).color(c.muted));
                ui.label(RichText::new(name.as_str()).strong());
                if is_main {
                    widgets::pill(ui, tr("Main"), c.local_branch);
                }
                if is_current {
                    widgets::pill(ui, tr("Open here"), c.accent);
                }
                if let Some(agent) = worktree.agent() {
                    widgets::pill(ui, &format!("{}  {agent}", icon::ROBOT), c.accent);
                }
                if worktree.is_locked {
                    let pill = widgets::pill(ui, tr("Locked"), c.warning);
                    if let Some(reason) = &worktree.lock_reason {
                        let _ = pill.on_hover_text(reason);
                    }
                }
                if worktree.is_prunable {
                    let pill = widgets::pill(ui, tr("Missing"), c.danger);
                    if let Some(reason) = &worktree.prunable_reason {
                        let _ = pill.on_hover_text(reason);
                    }
                }
            });
            ui.add(egui::Label::new(RichText::new(&worktree.path).monospace().small().color(c.muted)).wrap());

            // The HEAD line: the branch, or the detached commit, then its subject and age.
            ui.horizontal_wrapped(|ui| {
                let head = match (&worktree.branch, worktree.is_bare) {
                    (Some(branch), _) => format!("{}  {branch}", icon::GIT_BRANCH),
                    (None, true) => tr("Bare repository").to_string(),
                    (None, false) => {
                        let short = short_hash(worktree.head.as_deref().unwrap_or(""), 8);
                        format!("{}  {short}  {}", icon::GIT_COMMIT, tr("Detached"))
                    }
                };
                ui.label(RichText::new(head).small());
                if let Some(committed_at) = summary.and_then(|summary| summary.committed_at) {
                    ui.label(RichText::new(time_ago(committed_at)).small().color(c.muted));
                }
            });
            // The subject and status lines keep their height while the status is read, so the
            // buttons below stay put when it arrives: a card that grew under the pointer moved its
            // buttons between a press and its release, and the click was lost.
            let subject = summary.and_then(|summary| summary.subject.as_deref()).unwrap_or(" ");
            ui.add(egui::Label::new(RichText::new(subject).small()).truncate());

            let row_height = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), row_height),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_height(row_height);
                    match summary {
                        Some(summary) if summary.error.is_none() => status_line(ui, c, summary),
                        Some(summary) => {
                            if let Some(error) = &summary.error {
                                ui.add(egui::Label::new(RichText::new(error).small().color(c.warning)).truncate());
                            }
                        }
                        None => widgets::loading(ui, tr("Reading the worktree")),
                    }
                },
            );

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(idle && !is_current && !worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::ARROW_SQUARE_OUT, tr("Open")))).clicked() {
                    action = Some(WorktreeAction::Open(worktree.path.clone()));
                }
                if ui.add_enabled(!worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::FOLDER_OPEN, tr("Show in file manager")))).clicked() {
                    action = Some(WorktreeAction::Reveal(worktree.path.clone()));
                }
                if ui.button(format!("{}  {}", icon::COPY, tr("Copy path"))).clicked() {
                    action = Some(WorktreeAction::Copy(worktree.path.clone()));
                }
                if !is_main {
                    ui.menu_button(format!("{}  {}", icon::DOTS_THREE, tr("More")), |ui| {
                        if worktree.is_locked {
                            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::LOCK_OPEN, tr("Unlock")))).clicked() {
                                action = Some(WorktreeAction::Unlock(worktree.path.clone()));
                            }
                        } else if ui
                            .add_enabled(idle && !worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::LOCK, tr("Lock…"))))
                            .clicked()
                        {
                            action = Some(WorktreeAction::StartLock(worktree.path.clone()));
                        }
                        if ui
                            .add_enabled(idle && !is_current && removable_for_move(worktree), egui::Button::new(format!("{}  {}", icon::ARROW_RIGHT, tr("Move…"))))
                            .clicked()
                        {
                            action = Some(WorktreeAction::StartMove(worktree.path.clone()));
                        }
                    });
                }
                {
                    let hint = if worktree.is_locked {
                        tr("A locked worktree must be unlocked before it can be removed")
                    } else if is_main || is_current {
                        tr("The main worktree and the checkout open here cannot be removed")
                    } else {
                        tr("Remove this worktree and its folder")
                    };
                    let remove = ui.add_enabled(idle && removable, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Remove"))));
                    if remove.on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                        action = Some(WorktreeAction::AskRemove(worktree.path.clone()));
                    }
                }
            });

            let lock_open = matches!(editing.as_ref(), Some(Editing::Lock { path, .. }) if *path == worktree.path);
            if let (true, Some(Editing::Lock { path, reason })) = (lock_open, editing.as_mut()) {
                ui.add_space(6.0);
                labeled_field(ui, idle, reason, tr("Why it is locked (optional)").to_string(), 360.0, tr("Why it is locked (optional)"));
                ui.horizontal(|ui| {
                    if widgets::primary_button(ui, tr("Lock"), idle).clicked() {
                        action = Some(WorktreeAction::SubmitLock { path: path.clone(), reason: reason.clone() });
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        action = Some(WorktreeAction::CancelEditing);
                    }
                });
            }

            let move_open = matches!(editing.as_ref(), Some(Editing::Move { path, .. }) if *path == worktree.path);
            if let (true, Some(Editing::Move { path: _, parent, name })) = (move_open, editing.as_mut()) {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::FOLDER_OPEN, tr("Choose folder")))).clicked() {
                        if let Some(folder) = crate::file_dialog::pick_folder(tr("Choose where the worktree moves to")) {
                            *parent = folder.display().to_string();
                        }
                    }
                    labeled_field(ui, idle, parent, tr("Type a path or choose a folder").to_string(), 260.0, tr("New parent folder"));
                });
                labeled_field(ui, idle, name, String::new(), 320.0, tr("New folder name"));
                let destination = move_destination(parent, name);
                if let Some(destination) = &destination {
                    ui.label(RichText::new(tr_fmt!("Moves to {path}", path = destination.display())).small().color(c.muted));
                }
                ui.horizontal(|ui| {
                    let ready = idle && destination.as_ref().is_some_and(|destination| destination.as_path() != Path::new(&worktree.path));
                    if widgets::primary_button(ui, tr("Move"), ready).clicked() {
                        if let Some(destination) = destination.clone() {
                            action = Some(WorktreeAction::SubmitMove { path: worktree.path.clone(), destination });
                        }
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        action = Some(WorktreeAction::CancelEditing);
                    }
                });
            }

            if let Some(removal) = removal.as_mut().filter(|removal| removal.path == worktree.path) {
                ui.add_space(6.0);
                let read_error = summary.and_then(|summary| summary.error.clone());
                if let Some(error) = &read_error {
                    widgets::callout(ui, error, true);
                } else {
                    match removal.shown.clone() {
                        None => widgets::loading(ui, tr("Checking the worktree")),
                        Some((_, 0)) => match worktree.branch.as_deref().filter(|_| removal.delete_branch) {
                            Some(name) => widgets::callout(
                                ui,
                                &tr_fmt!(
                                    "Remove this worktree and its folder, then delete the branch {name} if it is merged? Git refuses if the folder has uncommitted or untracked files.",
                                    name = name
                                ),
                                true,
                            ),
                            None => widgets::callout(
                                ui,
                                tr("Remove this worktree and its folder? Git refuses if the folder has uncommitted or untracked files. The branch is kept."),
                                true,
                            ),
                        },
                        Some((_, changed)) => widgets::callout(
                            ui,
                            &tr_fmt!(
                                "This worktree has {count} uncommitted or untracked files. NiceGit saves a snapshot of them first (find it under Repository, Snapshots), then deletes the folder. Ignored files and files over the snapshot size limit are deleted without a copy.",
                                count = changed
                            ),
                            true,
                        ),
                    }
                }
                let shown = removal.shown.clone();
                if let Some(branch) = worktree.branch.as_ref().filter(|_| !worktree.is_bare) {
                    ui.add_space(4.0);
                    let text = tr_fmt!("Also delete the branch {name} if it is merged", name = branch.as_str());
                    widgets::checkbox(ui, idle, &mut removal.delete_branch, text);
                }
                ui.add_space(4.0);
                let dirty = matches!(&shown, Some((_, changed)) if *changed > 0);
                let ready = idle && read_error.is_none() && shown.is_some();
                let label = if dirty { tr("Save snapshot and remove") } else { tr("Remove worktree") };
                ui.horizontal(|ui| {
                    if widgets::danger_button(ui, &format!("{}  {}", icon::TRASH, label), ready).clicked() {
                        let fingerprint = match &shown {
                            Some((fingerprint, changed)) if *changed > 0 => Some(fingerprint.clone()),
                            _ => None,
                        };
                        let branch = match worktree.branch.as_ref().filter(|_| !worktree.is_bare) {
                            None => BranchPlan::None,
                            Some(name) if removal.delete_branch => match snapshot.branches.iter().find(|b| !b.is_remote && &b.name == name) {
                                Some(found) => BranchPlan::Delete(found.clone()),
                                None => BranchPlan::Keep(name.clone()),
                            },
                            Some(name) => BranchPlan::Keep(name.clone()),
                        };
                        action = Some(WorktreeAction::ConfirmRemove { path: worktree.path.clone(), fingerprint, branch });
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        action = Some(WorktreeAction::CancelRemove);
                    }
                });
            }
        });
    action
}

/// Whether a worktree may be moved: it must not be locked or missing (the main and open checkouts
/// are excluded by the caller).
fn removable_for_move(worktree: &Worktree) -> bool {
    !worktree.is_locked && !worktree.is_prunable
}

/// The destination of a move, when the parent and name are filled in and the name is a folder name.
fn move_destination(parent: &str, name: &str) -> Option<PathBuf> {
    let parent = parent.trim();
    let name = name.trim();
    (!parent.is_empty() && valid_folder(name)).then(|| PathBuf::from(parent).join(name))
}

/// The status line of a card: the changed-path counts and the position against its upstream.
/// The words describing a worktree's changes, each with whether it is a conflict. Empty when the
/// worktree has no changes.
pub(crate) fn status_words(summary: &WorktreeSummary) -> Vec<(String, bool)> {
    let mut words = Vec::new();
    if summary.staged > 0 {
        words.push((tr_fmt!("{count} staged", count = summary.staged), false));
    }
    if summary.unstaged > 0 {
        words.push((tr_fmt!("{count} changed", count = summary.unstaged), false));
    }
    if summary.untracked > 0 {
        words.push((tr_fmt!("{count} untracked", count = summary.untracked), false));
    }
    if summary.conflicted > 0 {
        words.push((tr_fmt!("{count} conflicted", count = summary.conflicted), true));
    }
    words
}

fn status_line(ui: &mut Ui, c: theme::Colors, summary: &WorktreeSummary) {
    ui.horizontal_wrapped(|ui| {
        if summary.changed_paths == 0 {
            ui.label(RichText::new(format!("{}  {}", icon::CHECK_CIRCLE, tr("Clean"))).color(c.muted));
        } else {
            let text = ui.visuals().text_color();
            for (index, (word, conflicted)) in status_words(summary).iter().enumerate() {
                if index > 0 {
                    ui.label(RichText::new("·").color(c.muted));
                }
                ui.label(RichText::new(word).color(if *conflicted { c.danger } else { text }));
            }
        }
        if summary.upstream.is_some() {
            let ahead = summary.ahead.unwrap_or(0);
            let behind = summary.behind.unwrap_or(0);
            if ahead == 0 && behind == 0 {
                ui.label(RichText::new(tr("Up to date")).color(c.muted));
            } else {
                if ahead > 0 {
                    ui.label(RichText::new(format!("↑{ahead}")).color(c.muted));
                }
                if behind > 0 {
                    ui.label(RichText::new(format!("↓{behind}")).color(c.muted));
                }
            }
        }
    });
}

/// The start choice for the current HEAD commit.
fn head_start(head: &str) -> StartChoice {
    StartChoice { label: tr_fmt!("Current HEAD ({short})", short = short_hash(head, 7)), id: head.to_string() }
}

/// The first `count` characters of a commit ID.
fn short_hash(hash: &str, count: usize) -> String {
    hash.chars().take(count).collect()
}

/// How long ago a Unix time was, in words.
pub(crate) fn time_ago(committed_at: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64);
    let minutes = (now - committed_at).max(0) / 60;
    match minutes {
        0 => tr("Just now").to_string(),
        1..=59 => tr_count("{count} minute ago", "{count} minutes ago", minutes as usize),
        _ => {
            let hours = minutes / 60;
            if hours < 24 {
                tr_count("{count} hour ago", "{count} hours ago", hours as usize)
            } else {
                tr_count("{count} day ago", "{count} days ago", (hours / 24) as usize)
            }
        }
    }
}

/// The folder name to create: the typed one, or the default derived from the choice.
fn effective_folder(typed: &str, default: Option<String>) -> Option<String> {
    let typed = typed.trim();
    let folder = if typed.is_empty() { default? } else { typed.to_string() };
    valid_folder(&folder).then_some(folder)
}

/// A folder name derived from a branch, with characters that do not suit folder names replaced.
pub(crate) fn folder_for(branch: &str) -> String {
    branch
        .chars()
        .map(|character| if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') { character } else { '-' })
        .collect()
}

fn valid_folder(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}
