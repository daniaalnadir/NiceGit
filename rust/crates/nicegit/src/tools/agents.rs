//! The Agents window: starts a coding agent on a task in a new linked worktree, then follows the
//! worktrees that agents made, with their live status and what they have added so far.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::agents::{branch_name_for_task, AgentKind, AgentProgress, AgentTask};
use nicegit_core::{Branch, GitError, Snapshot, Worktree, WorktreeSummary};

use crate::i18n::{tr, tr_count, tr_fmt};
use crate::tools::branch_compare::BranchCompareWindow;
use crate::tools::worktrees::{folder_for, time_ago, WorktreesWindow};
use crate::tools::{query, widgets, Ctx, Task, ToolWindow};

/// The commit a new agent worktree starts from: a local branch, or HEAD when no branch is checked
/// out. `tip` is the commit as it was shown when it was chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct StartFrom {
    label: String,
    /// The branch name, or empty when the start is a detached commit.
    branch: String,
    tip: String,
}

/// A start that was pressed, and waits for the worktree it creates to show in the snapshot.
struct PendingLaunch {
    destination: PathBuf,
    agent: AgentKind,
    task_text: String,
    /// Frames since Start was pressed. The action is only looked for from the second frame, since
    /// the app marks it busy after this frame is drawn.
    frames: u32,
    succeeded: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// The progress of one agent worktree, read in the background. `base` names what the progress is
/// measured from.
#[derive(Clone)]
struct ProgressEntry {
    path: String,
    base: String,
    result: Result<AgentProgress, String>,
}

/// One agent worktree whose progress is read: the revision it is compared with, and how that
/// revision is named on its card.
struct ProgressJob {
    path: String,
    branch: String,
    revision: String,
    label: String,
}

/// Starts coding agents on tasks in new worktrees, and lists the worktrees they made.
pub struct AgentsWindow {
    agent: AgentKind,
    task: String,
    start: Option<StartFrom>,
    /// True once the person picked the start, which then stops following the checked-out branch.
    start_picked: bool,
    branch: String,
    /// True once the person edits the branch, which then stops following the task.
    branch_edited: bool,
    parent: String,
    parent_prefilled: bool,
    pending_launch: Option<PendingLaunch>,
    summaries: Option<Task<nicegit_core::Result<Vec<WorktreeSummary>>>>,
    summaries_list: Vec<WorktreeSummary>,
    summaries_wanted: bool,
    summaries_error: Option<String>,
    progress: Option<Task<nicegit_core::Result<Vec<ProgressEntry>>>>,
    progress_list: Vec<ProgressEntry>,
    progress_wanted: bool,
    staged_patch: Option<Task<nicegit_core::Result<String>>>,
    copy_staged: bool,
    paths: BTreeMap<String, BTreeSet<String>>,
    overlaps: BTreeSet<String>,
}

impl AgentsWindow {
    pub fn with_prompt(task: String) -> Self {
        let branch = branch_name_for_task(&task);
        Self { task, branch, ..Self::new() }
    }
    pub fn new() -> Self {
        Self {
            agent: AgentKind::default(),
            task: String::new(),
            start: None,
            start_picked: false,
            branch: String::new(),
            branch_edited: false,
            parent: String::new(),
            parent_prefilled: false,
            pending_launch: None,
            summaries: None,
            summaries_list: Vec::new(),
            summaries_wanted: true,
            summaries_error: None,
            progress: None,
            progress_list: Vec::new(),
            progress_wanted: true,
            staged_patch: None,
            copy_staged: false,
            paths: Default::default(),
            overlaps: Default::default(),
        }
    }

    /// Reads the worktree summaries and the agents' progress when they are wanted and no read is
    /// running, and keeps the last good results. Never blocks.
    fn poll(&mut self, ctx: &egui::Context, cx: &Ctx) {
        let mut changed = false;
        if let Some(task) = self.summaries.as_mut() {
            if let Some(result) = task.get().cloned() {
                self.summaries = None;
                changed = true;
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
            self.summaries = Some(query(ctx, cx.repo, |client, dir| client.worktree_summaries(dir)));
        }

        if let Some(task) = self.progress.as_mut() {
            if let Some(result) = task.get().cloned() {
                self.progress = None;
                changed = true;
                // The read reports each worktree's failure itself, so a failed read keeps the last list.
                if let Ok(list) = result {
                    self.progress_list = list;
                }
            }
        }
        if self.progress.is_none() && self.progress_wanted {
            self.progress_wanted = false;
            let jobs = progress_jobs(cx.snapshot);
            if jobs.is_empty() {
                self.progress_list.clear();
                changed = true;
            } else {
                self.progress = Some(query(ctx, cx.repo, move |client, dir| {
                    Ok(jobs
                        .into_iter()
                        .map(|job| ProgressEntry {
                            path: job.path,
                            base: job.label,
                            result: client.agent_progress(&job.revision, &job.branch, dir).map_err(|error| error.to_string()),
                        })
                        .collect())
                }));
            }
        }
        if changed {
            self.paths.clear();
            for w in cx.snapshot.worktrees.iter().filter(|w| w.agent().is_some()) {
                let files = self.paths.entry(w.path.clone()).or_default();
                if let Some(Ok(progress)) = self.progress_list.iter().find(|p| p.path == w.path).map(|p| &p.result) {
                    files.extend(progress.paths.iter().cloned());
                }
                if let Some(summary) = self.summaries_list.iter().find(|s| s.path == w.path && s.error.is_none()) {
                    for entry in nicegit_core::parsers::parse_status_with_checkout(&summary.status_fingerprint).entries {
                        files.insert(entry.path);
                        files.extend(entry.original_path);
                    }
                }
            }
            let mut seen = BTreeSet::new();
            self.overlaps.clear();
            for file in self.paths.values().flatten() {
                if !seen.insert(file) {
                    self.overlaps.insert(file.clone());
                }
            }
        }
    }

    /// Opens the agent in its worktree once the action has finished and the worktree shows in the
    /// snapshot. The first frames after Start are skipped, as the app marks the action busy only
    /// after the frame that pressed Start is drawn.
    fn finish_launch(&mut self, cx: &mut Ctx) {
        let Some(pending) = self.pending_launch.as_mut() else { return };
        pending.frames += 1;
        if !cx.idle || pending.frames < 2 {
            return;
        }
        let Some(pending) = self.pending_launch.take() else { return };
        if !pending.succeeded.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        // A copy of the reference, so the worktree found below does not borrow `cx`.
        let snapshot: &Snapshot = cx.snapshot;
        let found = snapshot
            .worktrees
            .iter()
            .skip(1)
            .find(|worktree| worktree.agent_task.is_some() && same_folder(&worktree.path, &pending.destination));
        if let Some(worktree) = found {
            let (program, args) = pending.agent.command(&pending.task_text);
            cx.launch_agent(PathBuf::from(&worktree.path), program, args);
            // The task is cleared only if the person has not typed a new one meanwhile.
            if self.task.trim_end() == pending.task_text {
                self.task.clear();
                self.staged_patch = None;
                self.copy_staged = false;
                self.branch_edited = false;
                self.branch = branch_name_for_task(&self.task);
            }
        }
    }

    fn start_section(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let c = crate::ui::reading_colors(ui);
        let snapshot: &Snapshot = cx.snapshot;
        if !self.parent_prefilled {
            // Prefilled once, so a parent the person clears stays cleared.
            self.parent_prefilled = true;
            if self.parent.trim().is_empty() {
                if let (Some(parent), Some(name)) = (cx.repo.parent(), cx.repo.file_name()) {
                    self.parent = parent.join(format!("{}.worktrees", name.to_string_lossy())).display().to_string();
                }
            }
        }
        if self.start.is_none() && !self.start_picked {
            self.start = default_start(snapshot);
        }

        crate::ui::section_heading(ui, tr("Start an agent"));
        ui.label(
            RichText::new(tr(
                "Give a coding agent a task. NiceGit makes a new worktree on its own branch, opens it, and starts the agent in the terminal there.",
            ))
            .color(c.muted),
        );
        ui.add_space(8.0);

        ui.label(tr("Agent"));
        ui.horizontal_wrapped(|ui| {
            for kind in AgentKind::ALL {
                if ui.selectable_label(self.agent == kind, kind.title()).clicked() {
                    self.agent = kind;
                }
            }
        });
        ui.label(
            RichText::new(tr_fmt!(
                "Runs `{program}` in the built-in terminal. It must be installed and on your PATH.",
                program = self.agent.program()
            ))
            .small()
            .color(c.muted),
        );
        ui.add_space(8.0);

        ui.label(tr("Task"));
        let task_edit = egui::TextEdit::multiline(&mut self.task)
            .hint_text(tr("Describe the task, as you would to a colleague"))
            .desired_rows(4)
            .desired_width(f32::INFINITY);
        let response = ui.add(task_edit);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Task"));
        // The branch follows the task until the person edits the branch field.
        if response.changed() && !self.branch_edited {
            self.branch = branch_name_for_task(&self.task);
        }
        ui.add_space(8.0);

        egui::Grid::new("agent_start_form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Start from"));
            self.start_row(ui, snapshot);
            ui.end_row();

            ui.label(tr("Branch"));
            let branch_edit = egui::TextEdit::singleline(&mut self.branch).desired_width(320.0);
            let response = ui.add(branch_edit);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Branch"));
            if response.changed() {
                self.branch_edited = true;
            }
            ui.end_row();

            ui.label(tr("Parent folder"));
            let parent_edit = egui::TextEdit::singleline(&mut self.parent).desired_width(320.0);
            let response = ui.add(parent_edit);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Parent folder"));
            ui.end_row();
        });

        let destination = self.destination();
        if let Some(destination) = &destination {
            ui.label(RichText::new(tr_fmt!("Creates {path}", path = destination.display())).small().color(c.muted));
        }
        ui.add_space(8.0);

        if snapshot.staged_count() > 0 || self.staged_patch.is_some() {
            if ui.button(tr("Preview staged patch")).clicked() {
                self.copy_staged = false;
                self.staged_patch = Some(query(ui.ctx(), cx.repo, |client, dir| client.working_changes_patch(true, None, false, dir)));
            }
            if let Some(read) = self.staged_patch.as_mut() {
                match read.get() {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(e)) => {
                        ui.colored_label(c.warning, e.to_string());
                    }
                    Some(Ok(patch)) => {
                        if patch.len() > 100_000 || patch.contains("GIT binary patch") || patch.contains('�') {
                            ui.label(tr("Only small text patches can be copied."));
                        } else {
                            egui::ScrollArea::both().id_salt("preview staged").max_height(120.).show(ui, |ui| {
                                ui.monospace(patch);
                            });
                            ui.checkbox(&mut self.copy_staged, tr("Copy these staged changes into the new worktree"));
                        }
                    }
                }
            }
        }
        let blocker = self.blocker(cx, destination.as_deref());
        ui.horizontal(|ui| {
            let enabled = cx.idle && blocker.is_none();
            let start = widgets::primary_button(ui, &format!("{}  {}", icon::PLAY, tr("Start agent")), enabled);
            if start.clicked() {
                if let Some(destination) = destination.clone() {
                    self.start_agent(cx, destination);
                }
            }
            if let Some(reason) = blocker {
                ui.label(RichText::new(reason).small().color(c.muted));
            }
        });
    }

    /// The start picker: the checked-out branch by default, with HEAD first when detached.
    fn start_row(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        let mut options: Vec<StartFrom> = Vec::new();
        if !snapshot.is_on_branch() {
            options.extend(head_start(snapshot));
        }
        options.extend(snapshot.branches.iter().filter(|branch| !branch.is_remote && !branch.is_detached()).map(|branch| StartFrom {
            label: branch.name.clone(),
            branch: branch.name.clone(),
            tip: branch.tip.clone(),
        }));
        let selected = self.start.as_ref().map(|start| start.label.clone()).unwrap_or_else(|| tr("Choose a commit").to_string());
        let mut picked = None;
        egui::ComboBox::from_id_salt("agent_start").selected_text(selected).width(320.0).show_ui(ui, |ui| {
            for option in &options {
                let is_selected = self.start.as_ref().is_some_and(|current| current.branch == option.branch && current.tip == option.tip);
                if ui.selectable_label(is_selected, &option.label).clicked() {
                    picked = Some(option.clone());
                }
            }
        });
        if let Some(start) = picked {
            self.start = Some(start);
            self.start_picked = true;
        }
    }

    /// The folder the worktree will be created in, from the parent folder and the branch name.
    fn destination(&self) -> Option<PathBuf> {
        let parent = self.parent.trim();
        let branch = self.branch.trim();
        (!parent.is_empty() && !branch.is_empty()).then(|| PathBuf::from(parent).join(folder_for(branch)))
    }

    /// Why Start is not available, as the reason to show; None when it is available.
    fn blocker(&self, cx: &Ctx, destination: Option<&Path>) -> Option<&'static str> {
        if self.task.trim_start().starts_with('-') || self.task.contains('\0') || self.task.len() > 28000 {
            return Some(tr("Start with a sentence and keep the task under 28 KB."));
        }
        if self.task.trim().is_empty() {
            return Some(tr("Describe the task first."));
        }
        let branch = self.branch.trim();
        if branch.is_empty() {
            return Some(tr("Name the branch."));
        }
        if cx.snapshot.branches.iter().any(|existing| !existing.is_remote && existing.name == branch) {
            return Some(tr("A branch with that name already exists."));
        }
        if self.start.is_none() {
            return Some(tr("Choose a commit to start from."));
        }
        let Some(destination) = destination else { return Some(tr("Choose a parent folder.")) };
        if destination.exists() {
            return Some(tr("That folder already exists."));
        }
        if cx.editor_unsaved {
            return Some(tr("Save or close the file you are editing before starting an agent."));
        }
        None
    }

    /// Starts the agent: creates the branch and worktree from the commit shown, and records the
    /// task. The branch must still be at the shown tip when the action runs.
    fn start_agent(&mut self, cx: &mut Ctx, destination: PathBuf) {
        let Some(start) = self.start.clone() else { return };
        let task = AgentTask {
            agent: self.agent,
            task: self.task.trim_end().to_string(),
            base_branch: start.branch.clone(),
            base_commit: start.tip.clone(),
            started_at: now_seconds(),
        };
        let branch = self.branch.trim().to_string();
        let agent_name = self.agent.name();
        let action_destination = destination.clone();
        let succeeded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let patch = if self.copy_staged {
            let Some(Ok(patch)) = self.staged_patch.as_mut().and_then(|read| read.get()) else { return };
            Some(patch.clone())
        } else {
            None
        };
        self.pending_launch =
            Some(PendingLaunch { destination, agent: self.agent, task_text: task.task.clone(), frames: 0, succeeded: succeeded.clone() });
        cx.act(tr("Start agent"), move |client, dir| {
            if !task.base_branch.is_empty() {
                let current =
                    client.run(&["rev-parse", "--verify", "--end-of-options", &format!("refs/heads/{}", task.base_branch)], dir)?;
                if current.trim() != task.base_commit {
                    return Err(GitError::failed("agent", tr("The branch moved after it was shown. Review it again.")));
                }
            }
            if let Some(expected) = &patch {
                if client.working_changes_patch(true, None, false, dir)? != *expected {
                    return Err(GitError::failed("agent", tr("Staged changes moved. Preview them again.")));
                }
            }
            client.create_agent_worktree(&task, &branch, &task.base_commit, &action_destination, dir)?;
            if let Some(patch) = patch {
                client.require_checkout(&branch, Some(&task.base_commit), "agent", &action_destination)?;
                client.apply_patch(patch.as_bytes(), &action_destination)?;
            }
            succeeded.store(true, std::sync::atomic::Ordering::Release);
            Ok(Some(tr_fmt!("Started {agent} in {folder}.", agent = agent_name, folder = action_destination.display())))
        });
    }

    fn worktree_section(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let snapshot: &Snapshot = cx.snapshot;
        ui.horizontal(|ui| {
            crate::ui::section_heading(ui, tr("Agent worktrees"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icon::ARROW_CLOCKWISE, tr("Refresh"), true).clicked() {
                    self.summaries_wanted = true;
                    self.progress_wanted = true;
                }
            });
        });
        if let Some(error) = &self.summaries_error {
            widgets::callout(ui, &tr_fmt!("Could not read the worktrees: {error}", error = error), true);
        }

        // The worktrees agents made, newest task first; a worktree without a record comes last.
        let mut agent_worktrees: Vec<&Worktree> = snapshot.worktrees.iter().skip(1).filter(|worktree| worktree.agent().is_some()).collect();
        agent_worktrees.sort_by_key(|worktree| std::cmp::Reverse(worktree.agent_task.as_ref().map(|task| task.started_at)));
        if agent_worktrees.is_empty() {
            widgets::empty_state(
                ui,
                icon::ROBOT,
                tr("No agent worktrees yet. Start one above, or open a repository where Claude Code, Codex or Cursor made worktrees."),
            );
        }
        for worktree in agent_worktrees {
            self.agent_card(ui, cx, worktree);
            ui.add_space(6.0);
        }
    }

    /// One agent worktree: who ran it, its task, its changes and progress, and what to do next.
    fn agent_card(&self, ui: &mut Ui, cx: &mut Ctx, worktree: &Worktree) {
        let c = crate::ui::reading_colors(ui);
        let snapshot: &Snapshot = cx.snapshot;
        let idle = cx.idle;
        let summary = self.summaries_list.iter().find(|summary| summary.path == worktree.path);
        let progress = self.progress_list.iter().find(|entry| entry.path == worktree.path);
        let live = !worktree.is_prunable;
        let branch_tip: Option<&Branch> =
            worktree.branch.as_ref().and_then(|name| snapshot.branches.iter().find(|branch| !branch.is_remote && &branch.name == name));

        egui::Frame::new()
            .fill(c.card_bg)
            .stroke(egui::Stroke::new(1.0, c.border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::ROBOT).color(c.muted));
                    ui.label(RichText::new(worktree.agent().unwrap_or("")).strong());
                    let head = match &worktree.branch {
                        Some(branch) => format!("{}  {branch}", icon::GIT_BRANCH),
                        None => tr("detached").to_string(),
                    };
                    ui.label(RichText::new(head).small());
                    if let Some(task) = &worktree.agent_task {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(tr_fmt!("Started {time}", time = time_ago(task.started_at))).small().color(c.muted));
                        });
                    }
                });
                let summary_text = worktree
                    .agent_task
                    .as_ref()
                    .map(|task| task.summary())
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| worktree.folder_name());
                ui.add(egui::Label::new(RichText::new(summary_text)).truncate());

                // Both status rows keep their height while their values are read, so the buttons
                // below do not move when the values arrive.
                let row_height = ui.spacing().interact_size.y;
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), row_height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(row_height);
                        match summary {
                            Some(summary) => match &summary.error {
                                Some(error) => {
                                    ui.add(egui::Label::new(RichText::new(error).small().color(c.warning)).truncate());
                                }
                                None if summary.changed_paths == 0 => {
                                    ui.label(
                                        RichText::new(format!("{}  {}", icon::CHECK_CIRCLE, tr("No uncommitted changes"))).color(c.muted),
                                    );
                                }
                                None => {
                                    let text = tr_count("{count} changed file", "{count} changed files", summary.changed_paths);
                                    ui.label(text);
                                }
                            },
                            None if self.summaries.is_some() => widgets::loading(ui, tr("Reading the worktree")),
                            None => {}
                        }
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), row_height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(row_height);
                        match progress {
                            Some(ProgressEntry { base, result: Ok(progress), .. }) => {
                                ui.add(egui::Label::new(RichText::new(progress_words(progress, base)).small()).truncate());
                            }
                            Some(ProgressEntry { result: Err(error), .. }) => {
                                ui.add(egui::Label::new(RichText::new(error).small().color(c.warning)).truncate());
                            }
                            None if self.progress.is_some() => widgets::loading(ui, tr("Reading its progress")),
                            None => {}
                        }
                    },
                );

                if let Some(check) = crate::ui::branch_checks::check_for(cx.checks.as_deref(), branch_tip) {
                    let label = format!("PR #{} · {}", check.request.number, check.dot.label);
                    if let crate::git_ext::Forge::GitHub(repository) = check.forge {
                        if ui.link(label).on_hover_text(check.dot.hover).clicked() {
                            cx.open(Box::new(
                                crate::tools::pull_request_detail::PullRequestDetailWindow::new(repository.clone(), check.request.number)
                                    .on_checks(),
                            ));
                        }
                    } else {
                        ui.label(label).on_hover_text(check.dot.hover);
                    }
                }
                if let Some(files) = self.paths.get(&worktree.path).filter(|p| !p.is_empty()) {
                    let common = files.iter().filter(|p| self.overlaps.contains(*p)).count();
                    if common > 0 {
                        ui.colored_label(c.warning, format!("{} · {common}", tr("Also edited by another agent")));
                    }
                    ui.push_id(&worktree.path, |ui| {
                        ui.collapsing(format!("{} ({})", tr("Changed files"), files.len()), |ui| {
                            for p in files {
                                if self.overlaps.contains(p) {
                                    ui.colored_label(c.warning, p);
                                } else {
                                    ui.label(p);
                                }
                            }
                        });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let open = idle && live && worktree.path != snapshot.root_path;
                    if ui.add_enabled(open, egui::Button::new(format!("{}  {}", icon::ARROW_SQUARE_OUT, tr("Open")))).clicked() {
                        cx.open_repository(PathBuf::from(&worktree.path));
                    }
                    let review = live && branch_tip.is_some();
                    if ui.add_enabled(review, egui::Button::new(format!("{}  {}", icon::GIT_DIFF, tr("Review changes")))).clicked() {
                        if let Some(branch) = branch_tip {
                            cx.open(Box::new(BranchCompareWindow::new(
                                branch.name.clone(),
                                branch.tip.clone(),
                                snapshot.current_branch.clone(),
                            )));
                        }
                    }
                    if let (Some(task), Some(branch)) = (&worktree.agent_task, branch_tip) {
                        if ui.add_enabled(review && idle, egui::Button::new(tr("AI review"))).clicked() {
                            cx.requests.push(super::Request::ReviewAgent {
                                task: task.task.clone(),
                                base: task.base_commit.clone(),
                                head: branch.tip.clone(),
                            });
                        }
                    }
                    let merge_target = branch_tip.filter(|branch| branch.name != snapshot.current_branch);
                    let merge_label = if snapshot.is_on_branch() {
                        tr_fmt!("Merge into {branch}…", branch = snapshot.current_branch.as_str())
                    } else {
                        tr("Merge…").to_string()
                    };
                    let merge = idle && live && snapshot.is_on_branch() && merge_target.is_some();
                    if ui.add_enabled(merge, egui::Button::new(format!("{}  {}", icon::GIT_MERGE, merge_label))).clicked() {
                        if let Some(branch) = merge_target {
                            cx.request_merge(branch.clone());
                        }
                    }
                    let pull_request = live && branch_tip.is_some();
                    let pull_request_button = egui::Button::new(format!("{}  {}", icon::GIT_PULL_REQUEST, tr("Create pull request…")));
                    if ui.add_enabled(pull_request, pull_request_button).clicked() {
                        if let Some(branch) = branch_tip {
                            cx.create_pull_request(branch.name.clone());
                        }
                    }
                    let discard = idle && !worktree.is_locked && worktree.path != snapshot.root_path;
                    let hint =
                        tr("Remove this worktree and its folder, after review. Its uncommitted files are saved as a snapshot first.");
                    let discard_button = widgets::danger_button(ui, &format!("{}  {}", icon::TRASH, tr("Discard…")), discard);
                    if discard_button.on_hover_text(hint).clicked() {
                        cx.open(Box::new(WorktreesWindow::confirming_removal(worktree.path.clone())));
                    }
                });
            });
    }
}

impl Default for AgentsWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolWindow for AgentsWindow {
    fn id(&self) -> String {
        "agents".to_string()
    }

    fn title(&self) -> String {
        tr("Agents").to_string()
    }

    fn default_size(&self) -> egui::Vec2 {
        egui::vec2(952.0, 720.0)
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        self.finish_launch(cx);
        self.poll(ui.ctx(), cx);
        if !cx.idle {
            widgets::loading(ui, tr("An action is running. Controls return when it finishes."));
            ui.add_space(6.0);
        }
        crate::ui::windows::sections(ui, [(icon::ROBOT, tr("Start an agent")), (icon::FOLDERS, tr("Agent worktrees"))], |ui, anchors| {
            anchors.mark(ui, 0);
            self.start_section(ui, cx);
            anchors.mark(ui, 1);
            self.worktree_section(ui, cx);
        });
    }

    fn repository_changed(&mut self, snapshot: &Snapshot) {
        self.summaries_wanted = true;
        self.progress_wanted = true;
        if !self.start_picked {
            self.start = default_start(snapshot);
        }
    }
}

/// The start a new agent begins from when none is picked: the checked-out branch, or HEAD.
fn default_start(snapshot: &Snapshot) -> Option<StartFrom> {
    if snapshot.is_on_branch() {
        if let Some(branch) = snapshot.branches.iter().find(|branch| !branch.is_remote && branch.name == snapshot.current_branch) {
            return Some(StartFrom { label: branch.name.clone(), branch: branch.name.clone(), tip: branch.tip.clone() });
        }
    }
    head_start(snapshot)
}

/// The detached HEAD start, when HEAD has a commit.
fn head_start(snapshot: &Snapshot) -> Option<StartFrom> {
    let head = snapshot.head_hash.as_ref()?;
    Some(StartFrom { label: tr("HEAD (detached)").to_string(), branch: String::new(), tip: head.clone() })
}

/// The agent worktrees whose progress is read: each one with a branch and something to compare
/// with. The base is the branch the agent started from when that branch still exists, else the
/// commit it started from. A worktree without a record is compared with the checked-out branch.
fn progress_jobs(snapshot: &Snapshot) -> Vec<ProgressJob> {
    let mut jobs = Vec::new();
    for worktree in snapshot.worktrees.iter().skip(1).filter(|worktree| !worktree.is_prunable && worktree.agent().is_some()) {
        let Some(branch) = worktree.branch.clone() else { continue };
        let (revision, label) = match worktree.agent_task.as_ref() {
            Some(task) if !task.base_branch.is_empty() && has_local_branch(snapshot, &task.base_branch) => {
                (task.base_branch.clone(), task.base_branch.clone())
            }
            Some(task) => (task.base_commit.clone(), short_hash(&task.base_commit, 8)),
            None if snapshot.is_on_branch() && snapshot.current_branch != branch => {
                (snapshot.current_branch.clone(), snapshot.current_branch.clone())
            }
            None => continue,
        };
        if revision.is_empty() {
            continue;
        }
        jobs.push(ProgressJob { path: worktree.path.clone(), branch, revision, label });
    }
    jobs
}

fn has_local_branch(snapshot: &Snapshot, name: &str) -> bool {
    snapshot.branches.iter().any(|branch| !branch.is_remote && branch.name == name)
}

/// The progress words of a card: commits, files, and line totals since `base`.
fn progress_words(progress: &AgentProgress, base: &str) -> String {
    format!(
        "{} · {} · +{} −{} {}",
        tr_count("{count} commit", "{count} commits", progress.commits),
        tr_count("{count} file", "{count} files", progress.files),
        progress.insertions,
        progress.deletions,
        tr_fmt!("since {base}", base = base),
    )
}

/// Whether the worktree at `path` is the folder `destination`, comparing canonical paths when both
/// exist.
fn same_folder(path: &str, destination: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(destination)) {
        (Ok(a), Ok(b)) => a == b,
        _ => Path::new(path) == destination,
    }
}

/// The first `count` characters of a commit ID.
fn short_hash(hash: &str, count: usize) -> String {
    hash.chars().take(count).collect()
}

fn now_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64)
}
