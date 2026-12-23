use super::*;
use crate::i18n::{tr, tr_count, tr_fmt};
#[derive(Default)]
pub(super) struct Fleet {
    prompt: String,
    kind: AgentKind,
    depends: Option<u64>,
    automatic: bool,
    compare: bool,
    review: bool,
    tests: String,
    selected: Option<u64>,
    other: Option<u64>,
    reply: String,
    managing: bool,
    confirm: Option<bool>,
    batch: Option<Task<String>>,
    report: String,
    query: String,
    manual_review: Option<(u64, Task<Result<String, String>>)>,
    /// Lets Cursor edit files and run commands without asking, for a Cursor task.
    force: bool,
    /// Off means the task starts from the dependency's result (the default).
    unchained: bool,
    /// The history record whose delete button was pressed once and waits for a second press.
    delete_armed: Option<u64>,
}
fn pin(ui: &mut Ui, b: &mut Book, id: String) {
    let pinned = b.pins.contains(&id);
    if ui
        .selectable_label(pinned, if pinned { icon::STAR } else { icon::PUSH_PIN })
        .on_hover_text(if pinned { "Unpin" } else { "Pin" })
        .clicked()
    {
        if pinned {
            b.pins.remove(&id);
        } else {
            b.pins.insert(id);
        }
    }
}
fn gate(app: &NiceGitApp, r: &Run) -> bool {
    app.repos.iter().any(|repo| {
        repo.snapshot.as_ref().is_some_and(|s| {
            s.root_path == r.root
                && (r.followup || r.chain || (s.current_branch == r.branch && s.head_hash.as_ref() == Some(&r.head)))
                && s.operation.is_none()
        })
    })
}
impl Mission {
    pub(super) fn dashboard(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        let c = ui::reading_colors(ui);
        let work = app.repos.iter().filter_map(|r| r.snapshot.clone()).collect::<Vec<_>>();
        self.picked.retain(|path| work.iter().any(|s| s.root_path == *path));
        let mut order = work.clone();
        order.sort_by_key(|r| (r.root_path != s.root_path, !b.pins.contains(&r.root_path)));
        let dirty = !s.status.is_empty();
        let conflict = s.status.iter().any(|e| e.kind == StatusKind::Conflicted);
        let running = self.running.len();
        let queued = b.runs.iter().filter(|r| r.state == "Queued").count();
        let pending = running + queued > 0;
        ui.add_space(4.);
        ui.horizontal(|ui| {
            app.sprig_picture(ui, if dirty || pending { ui::onboarding::Pose::Point } else { ui::onboarding::Pose::Cheer }, 72.);
            ui.add_space(6.);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let heading = if conflict {
                    tr("Resolve conflicts before committing.").to_string()
                } else if dirty {
                    tr_count("{count} changed file", "{count} changed files", s.status.len())
                } else {
                    tr("No uncommitted changes").to_string()
                };
                title(ui, &heading);
                ui.add(egui::Label::new(RichText::new(format!("{}   /   {}", s.name, s.current_branch)).color(c.muted)).truncate())
                    .on_hover_text(&s.root_path);
                ui.horizontal_wrapped(|ui| {
                    if dirty && widgets::primary_button(ui, tr("Review changes"), true).clicked() {
                        self.page = Page::Review;
                    }
                    let new_task = if dirty { ui.button(tr("New task…")) } else { widgets::primary_button(ui, tr("New task…"), true) };
                    if new_task.clicked() {
                        self.page = Page::Queue;
                    }
                });
            });
        });
        ui.add_space(12.);
        if pending {
            ui.horizontal_wrapped(|ui| {
                if ui.link(format!("{}   {running} running · {queued} queued", icon::ROBOT)).clicked() {
                    self.page = Page::Queue;
                }
            });
        }
        pad(ui);
        ui.horizontal(|ui| {
            if work.len() == 1 && !self.fleet.managing {
                ui.label(RichText::new(tr("Repository")).color(c.muted));
                if let (Some(a), Some(d)) = (s.ahead, s.behind) {
                    help(ui, format!("↑ {a}   ↓ {d}"));
                }
            } else if !self.fleet.managing {
                ui.strong(tr("Other repositories"));
            } else {
                ui.strong(tr_count("{count} repository", "{count} repositories", work.len()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let action = if self.fleet.managing { tr("Finish") } else { tr("Manage") };
                if ui.button(action).clicked() {
                    self.fleet.managing = !self.fleet.managing;
                    self.picked.clear();
                    self.fleet.confirm = None;
                }
                if widgets::icon_button(ui, icon::ARROW_CLOCKWISE, tr("Refresh"), app.idle()).clicked() {
                    for i in 0..app.repos.len() {
                        if app.repos[i].snapshot.is_some() {
                            app.load_repo(i, false);
                        }
                    }
                }
            });
        });
        let mut switch = None;
        let managing = self.fleet.managing;
        if managing || order.len() > 1 {
            egui::ScrollArea::vertical()
                .id_salt("overview list")
                .max_height(if managing { 136. } else { 210. })
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for repo in order.iter().filter(|r| managing || r.root_path != s.root_path) {
                        let root = &repo.root_path;
                        let current = root == &s.root_path;
                        ui.push_id(root, |ui| {
                            ui.horizontal(|ui| {
                                if managing {
                                    let mut selected = self.picked.contains(root);
                                    if ui.checkbox(&mut selected, "").on_hover_text(tr("Select for batch action")).changed() {
                                        if selected {
                                            self.picked.insert(root.clone());
                                        } else {
                                            self.picked.remove(root);
                                        }
                                    }
                                    pin(ui, b, root.clone());
                                }
                                let name = RichText::new(&repo.name).font(theme::strong(15.)).color(if current {
                                    c.accent
                                } else {
                                    ui.visuals().text_color()
                                });
                                let col = (ui.available_width() - 150.).max(100.);
                                let label_width = (col * 0.50).min(210.);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(label_width, 32.),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(label_width);
                                        if ui.add(egui::Button::new(name).frame(false).truncate()).on_hover_text(root).clicked()
                                            && app.idle()
                                            && !app.has_unsaved_editor()
                                        {
                                            switch = Some(root.clone());
                                        }
                                    },
                                );
                                let branch = format!("{} {}", icon::GIT_BRANCH, repo.current_branch);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col - label_width, 32.),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(col - label_width);
                                        ui.add(egui::Label::new(RichText::new(&branch).color(c.muted).size(13.5)).truncate())
                                            .on_hover_text(branch);
                                    },
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let status = if let Some(op) = repo.operation {
                                        op.name().to_string()
                                    } else if !repo.status.is_empty() {
                                        tr_count("{count} changed file", "{count} changed files", repo.status.len())
                                    } else if repo.ahead.unwrap_or(0) + repo.behind.unwrap_or(0) > 0 {
                                        format!("↑ {}  ↓ {}", repo.ahead.unwrap_or(0), repo.behind.unwrap_or(0))
                                    } else {
                                        tr("Clean").into()
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&status)
                                                .color(if repo.operation.is_some() { c.warning } else { c.muted })
                                                .size(13.5),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(status);
                                });
                            });
                        });
                    }
                });
        }
        if let Some(root) = switch.take() {
            if let Some(i) = app.repos.iter().position(|r| r.snapshot.as_ref().is_some_and(|s| s.root_path == root)) {
                app.switch_to(i);
            }
            return;
        }
        if managing {
            let ok = app.idle() && self.fleet.batch.is_none() && !self.picked.is_empty() && !app.has_unsaved_editor();
            ui.horizontal_wrapped(|ui| {
                if ui.button(crate::i18n::tr("Select all")).clicked() {
                    self.picked = order.iter().map(|r| r.root_path.clone()).collect();
                }
                if ui.add_enabled(ok, egui::Button::new(crate::i18n::tr("Fetch selected…"))).clicked() {
                    self.fleet.confirm = Some(false);
                }
                if ui.add_enabled(ok, egui::Button::new(crate::i18n::tr("Pull selected…"))).clicked() {
                    self.fleet.confirm = Some(true);
                }
            });
            if let Some(pull) = self.fleet.confirm {
                let list = work.iter().filter(|r| self.picked.contains(&r.root_path)).cloned().collect::<Vec<_>>();
                let operation = if pull { "Pull" } else { "Fetch" };
                ui.strong(format!("{operation} · {} repositories", list.len()));
                for r in &list {
                    line(ui, format!("{} / {}   {}", r.name, r.current_branch, r.upstream.as_deref().unwrap_or("—")));
                }
                if pull {
                    help(ui, "Only clean tracking branches are pulled. Each uses its configured pull strategy.")
                }
                ui.horizontal(|ui| {
                    if widgets::primary_button(ui, operation, ok).clicked() {
                        app.busy = Some(format!("{operation} selected repositories"));
                        self.fleet.confirm = None;
                        self.fleet.batch = Some(Task::spawn(ui.ctx(), move || batch(list, pull)));
                    }
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        self.fleet.confirm = None;
                    }
                });
            }
        }
        if self.fleet.batch.is_some() {
            ui.spinner();
        }
        if !self.fleet.report.is_empty() {
            ui.label(&self.fleet.report);
        }
        pad(ui);
        ui.collapsing(tr("Agent activity"), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Sessions")).clicked() {
                    self.page = Page::History;
                }
                if ui.button(tr("Worktrees…")).clicked() {
                    self.open = false;
                    app.open_tool(Box::new(tools::agents::AgentsWindow::new()));
                }
            });
            let mut n = 0;
            for r in b.runs.iter().rev().take(10) {
                n += 1;
                ui.horizontal(|ui| {
                    badge(ui, &r.state, r.state != "Failed");
                    if ui.link(format!("{} · {}", r.kind().title(), r.task.lines().next().unwrap_or(""))).clicked() {
                        self.fleet.selected = Some(r.id);
                        self.page = if r.state == "Queued" { Page::Queue } else { Page::History };
                    }
                });
                if let Some(test) = r.test_result.lines().next() {
                    help(ui, test);
                }
                if let Some(job) = self.running.get(&r.id) {
                    line(ui, job.live.latest().lines().last().unwrap_or(""));
                }
            }
            let mut seen = BTreeSet::new();
            for repo in &app.repos {
                let Some(snap) = repo.snapshot.as_ref() else { continue };
                for w in snap.worktrees.iter().filter(|w| w.agent().is_some() && !w.is_prunable) {
                    if !seen.insert(&w.path) {
                        continue;
                    }
                    n += 1;
                    let status = repo.worktree_summaries.iter().find(|v| v.path == w.path);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::ROBOT).color(c.accent));
                        ui.strong(w.agent().unwrap_or(""));
                        line(ui, format!("{} / {}", snap.name, w.branch.as_deref().unwrap_or("detached")));
                        if let Some(status) = status {
                            ui.label(format!("{} edits", status.changed_paths));
                        }
                    });
                    if let Some(task) = &w.agent_task {
                        help(ui, task.summary());
                    }
                }
            }
            if n == 0 {
                help(ui, "Queue a task to follow its output, tests and changes here.");
            }
        });
        if !b.pins.is_empty() {
            ui.collapsing(tr("Pinned shortcuts"), |ui| {
                let mut pinned = false;
                for repo in &app.repos {
                    if let Some(r) = repo.snapshot.as_ref().filter(|r| b.pins.contains(&r.root_path)) {
                        pinned = true;
                        if ui.link(&r.name).on_hover_text(&r.root_path).clicked() && app.idle() && !app.has_unsaved_editor() {
                            switch = Some(r.root_path.clone());
                        }
                    }
                    if let Some(Some(req)) = repo.open_requests.as_ref().and_then(|t| t.peek()) {
                        let mut shown = BTreeSet::new();
                        for pr in req.checks.values().filter(|r| b.pins.contains(&r.url) && shown.insert(&r.url)) {
                            pinned = true;
                            if ui.link(format!("#{}  {}", pr.number, pr.title)).clicked() {
                                ui::changes::open_url(&pr.url);
                            }
                        }
                    }
                }
                for branch in s.branches.iter().filter(|br| b.pins.contains(&format!("{}\0{}", s.root_path, br.full_ref()))) {
                    pinned = true;
                    if ui.link(&branch.name).clicked() {
                        app.select_commit(branch.tip.clone());
                        self.open = false;
                    }
                }
                for r in b.runs.iter().rev().filter(|r| b.pins.contains(&format!("run:{}", r.id))) {
                    pinned = true;
                    if ui.link(format!("{} · {}", r.kind().title(), r.task.chars().take(50).collect::<String>())).clicked() {
                        self.fleet.selected = Some(r.id);
                        self.page = Page::History;
                    }
                }
                if !pinned {
                    help(ui, "Pin branches in Simulate merge and tasks in Sessions.");
                }
            });
        }
        if let Some(root) = switch {
            if let Some(i) = app.repos.iter().position(|r| r.snapshot.as_ref().is_some_and(|s| s.root_path == root)) {
                app.switch_to(i);
            }
            return;
        }
        ui.collapsing(tr("Recent activity"), |ui| {
            for event in b.events.iter().take(3) {
                line(ui, event);
            }
            for commit in s.commits.iter().filter(|v| Some(&v.hash) != s.head_hash.as_ref()).take(4) {
                ui.horizontal(|ui| {
                    ui.monospace(&commit.short_hash);
                    if ui.add(egui::Button::new(&commit.subject).frame(false).truncate()).clicked() && app.idle() {
                        app.select_commit(commit.hash.clone());
                        self.open = false;
                    }
                    help(ui, &commit.relative_date);
                });
            }
        });
        if let Some(req) = app.shown_requests().filter(|r| !r.checks.is_empty()) {
            ui.collapsing("Pull requests", |ui| {
                for pr in req.checks.values() {
                    ui.horizontal(|ui| {
                        pin(ui, b, pr.url.clone());
                        if ui.link(format!("#{}  {}", pr.number, pr.title)).clicked() {
                            app.open_request_checks(&req.forge, pr);
                            self.open = false;
                        }
                    });
                }
            });
        }
    }

    fn start_job(&mut self, ctx: &Context, app: &NiceGitApp, b: &mut Book, id: u64) {
        let Some(index) = b.runs.iter().position(|r| r.id == id) else { return };
        let r = &b.runs[index];
        // A chained run starts from its dependency's result, read now so it includes the latest work.
        let (start, from) = if r.chain {
            r.depends.and_then(|dep| b.runs.iter().find(|v| v.id == dep)).map(|v| (v.result_head.clone(), v.revision())).unwrap_or_default()
        } else {
            Default::default()
        };
        if !r.ready(&b.runs) || !app.idle() || app.has_unsaved_editor() || !gate(app, r) || (r.chain && start.is_empty()) {
            self.notice = "The checkout or prerequisites changed. Review the task again.".into();
            self.auto.remove(&id);
            return;
        }
        let mut conversation = r.conversation;
        for earlier in b.runs.iter().filter(|v| !r.session.is_empty() && v.session == r.session) {
            for (most, used) in conversation.iter_mut().zip(earlier.conversation) {
                *most = (*most).max(used);
            }
        }
        let run = &mut b.runs[index];
        run.conversation = conversation;
        run.start = start;
        run.from = from;
        run.state = "Running".into();
        run.started = now();
        self.running.insert(id, jobs::start(ctx, run.clone()));
        self.auto.remove(&id);
        self.notice = format!("Started {}", run.kind().title());
    }

    pub(super) fn poll_jobs(&mut self, ctx: &Context, app: &mut NiceGitApp, b: &mut Book) {
        if self.running.is_empty() && self.auto.is_empty() && self.fleet.batch.is_none() && self.fleet.manual_review.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if let Some(report) = self.fleet.batch.as_mut().and_then(Task::get).cloned() {
            self.fleet.report = report.clone();
            b.announce(report);
            self.fleet.batch = None;
            app.busy = None;
            for i in 0..app.repos.len() {
                if app.repos[i].snapshot.is_some() {
                    app.load_repo(i, false);
                }
            }
        }
        if let Some((id, task)) = &mut self.fleet.manual_review {
            if let Some(result) = task.get() {
                if let Some(r) = b.runs.iter_mut().find(|r| r.id == *id) {
                    r.review = result.clone().unwrap_or_else(|e| e);
                }
                self.fleet.manual_review = None;
                b.announce("Local review finished".into());
            }
        }
        let mut done = vec![];
        for (&id, job) in &mut self.running {
            if let Some(run) = job.task.get() {
                done.push((id, run.clone()));
            }
        }
        for (id, run) in done {
            self.running.remove(&id);
            let outcome = if run.state == "Done" && run.no_changes { tr("Done, no files changed").to_string() } else { run.state.clone() };
            let msg = format!("{} · {} · {}", run.kind().title(), outcome, run.task.lines().next().unwrap_or_default());
            b.announce(msg.clone());
            app.notify(msg, run.state == "Failed");
            if let Some(slot) = b.runs.iter_mut().find(|r| r.id == id) {
                *slot = run;
            }
            trim_history(b);
            if app.idle() {
                app.load(false);
            }
        }
        if self.running.len() < 2 && app.idle() && !app.has_unsaved_editor() {
            if let Some(id) = b.runs.iter().find(|r| self.auto.contains(&r.id) && r.ready(&b.runs) && gate(app, r)).map(|r| r.id) {
                self.start_job(ctx, app, b, id);
            }
        }
    }
    pub(super) fn queue(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        title(ui, crate::i18n::tr("Agent queue"));
        help(ui, tr("New worktrees start from a commit. Uncommitted files stay here."));
        let q = &mut self.fleet;
        if q.depends.is_some_and(|id| !b.runs.iter().any(|r| r.root == s.root_path && r.id == id)) {
            q.depends = None;
        }
        ui.horizontal_wrapped(|ui| {
            for kind in AgentKind::ALL {
                ui.selectable_value(&mut q.kind, kind, kind.title());
            }
        });
        match self.programs.state(q.kind) {
            programs::State::Unknown => self.programs.request(ui.ctx(), q.kind, false),
            programs::State::Missing => {
                ui.horizontal_wrapped(|ui| {
                    let warning = theme::of(ui).warning;
                    ui.colored_label(
                        warning,
                        tr_fmt!(
                            "{agent} was not found on this computer. Install it and sign in, then press Refresh.",
                            agent = q.kind.title()
                        ),
                    );
                    if ui.button(tr("Refresh")).clicked() {
                        self.programs.request(ui.ctx(), q.kind, true);
                    }
                });
            }
            programs::State::Found => {}
        }
        if q.kind == AgentKind::Cursor {
            ui.checkbox(&mut q.force, tr("Let Cursor edit files and run commands without asking"));
            help(ui, tr("Cursor only suggests edits unless this is on."));
        }
        note(ui, &mut q.prompt, crate::i18n::tr("Describe the task"), 3);
        egui::CollapsingHeader::new(tr("Task options"))
            .default_open(q.automatic || q.depends.is_some() || q.compare || q.review || !q.tests.is_empty())
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let name = q
                        .depends
                        .and_then(|id| b.runs.iter().find(|v| v.id == id))
                        .map(|r| r.task.chars().take(35).collect::<String>())
                        .unwrap_or_else(|| crate::i18n::tr("No dependency").into());
                    egui::ComboBox::from_id_salt("after").selected_text(name).show_ui(ui, |ui| {
                        ui.selectable_value(&mut q.depends, None, crate::i18n::tr("No dependency"));
                        for r in b.runs.iter().filter(|r| r.root == s.root_path).rev() {
                            ui.selectable_value(
                                &mut q.depends,
                                Some(r.id),
                                format!("{} · {}", r.kind().title(), r.task.chars().take(35).collect::<String>()),
                            );
                        }
                    });
                    if q.depends.is_some() {
                        let mut chain = !q.unchained;
                        ui.checkbox(&mut chain, tr("Start from that task's result"));
                        q.unchained = !chain;
                    }
                    ui.checkbox(&mut q.compare, crate::i18n::tr("Compare two agents"));
                });
                ui.checkbox(&mut q.automatic, crate::i18n::tr("Start automatically when ready in this session"));
                ui.collapsing(crate::i18n::tr("Checks after completion"), |ui| {
                    help(ui, "This command runs in the agent's worktree and can execute the code it wrote.");
                    edit(ui, &mut q.tests, crate::i18n::tr("Test command"), f32::INFINITY);
                    ui.checkbox(&mut q.review, "Review with a local model after the agent finishes");
                    if q.review {
                        edit(ui, &mut app.settings.assistant_model, "Ollama model", 300.);
                    }
                });
            });
        if !q.tests.is_empty() {
            ui.monospace(format!("{}: {}", tr("Test command"), q.tests));
        }
        if q.review {
            help(ui, format!("{} · {}", tr("Local model"), app.settings.assistant_model));
        }
        if let Some(dep) = q.depends.and_then(|id| b.runs.iter().find(|v| v.id == id)) {
            help(ui, format!("After {}", dep.task.chars().take(40).collect::<String>()));
        }
        if q.automatic {
            ui.colored_label(theme::of(ui).warning, tr("Start automatically when ready in this session"));
        }
        help(ui, "The selected CLI receives this prompt and can use its normal permissions. Task history is saved locally.");
        let can = s.operation.is_none()
            && s.head_hash.is_some()
            && s.is_on_branch()
            && !q.prompt.trim().is_empty()
            && !q.prompt.trim_start().starts_with('-')
            && q.prompt.len() <= 28000
            && (!q.review || !app.settings.assistant_model.trim().is_empty());
        let second = if q.kind == AgentKind::Codex { AgentKind::Claude } else { AgentKind::Codex };
        let label =
            if q.compare { format!("Queue {} and {}", q.kind.title(), second.title()) } else { crate::i18n::tr("Queue task").into() };
        if widgets::primary_button(ui, &label, can).clicked() {
            for agent in [q.kind, second].into_iter().take(if q.compare { 2 } else { 1 }) {
                let id = next_id(b);
                let folder = Path::new(&s.root_path).with_file_name(format!("{}-task-{id}", s.name));
                b.runs.push(Run {
                    id,
                    root: s.root_path.clone(),
                    branch: s.current_branch.clone(),
                    head: s.head_hash.clone().unwrap_or_default(),
                    folder: folder.to_string_lossy().into_owned(),
                    agent: agent.id().into(),
                    task: q.prompt.trim().into(),
                    state: "Queued".into(),
                    depends: q.depends,
                    chain: q.depends.is_some() && !q.unchained,
                    test: q.tests.trim().into(),
                    auto_review: q.review,
                    model: app.settings.assistant_model.clone(),
                    force: q.force && agent == AgentKind::Cursor,
                    ..Default::default()
                });
                if q.automatic {
                    self.auto.insert(id);
                }
                if q.compare {
                    if agent == q.kind {
                        q.selected = Some(id)
                    } else {
                        q.other = Some(id)
                    }
                }
            }
            q.prompt.clear();
            q.automatic = false;
            q.depends = None;
            q.force = false;
        }
        if !b.runs.iter().any(|r| r.state == "Queued" || r.state == "Running") {
            return;
        }
        pad(ui);
        ui.heading(crate::i18n::tr("Pending and running"));

        let mut start = None;
        let mut cancel = None;
        for r in b.runs.iter().rev().filter(|r| matches!(r.state.as_str(), "Queued" | "Running")) {
            ui.push_id(r.id, |ui| {
                let ready = r.ready(&b.runs);
                ui.horizontal_wrapped(|ui| {
                    ui.strong(r.kind().title());
                    badge(
                        ui,
                        if ready {
                            "Ready"
                        } else if r.state == "Queued" {
                            "Waiting"
                        } else {
                            "Running"
                        },
                        ready,
                    );
                    if let Some(dep) = r.depends.and_then(|id| b.runs.iter().find(|v| v.id == id)) {
                        help(ui, format!("After {} · {}", dep.task.chars().take(25).collect::<String>(), dep.state));
                    }
                    if self.auto.contains(&r.id) {
                        ui.label("Automatic");
                    }
                    if ui
                        .add_enabled(
                            ready && gate(app, r) && !app.has_unsaved_editor() && app.idle(),
                            egui::Button::new(crate::i18n::tr("Start")),
                        )
                        .clicked()
                    {
                        start = Some(r.id);
                    }
                    if ui.button(if ready || r.state == "Queued" { "Cancel" } else { "Stop" }).clicked() {
                        cancel = Some(r.id);
                    }
                });
                if ready && !gate(app, r) {
                    help(ui, "Reopen the original branch at its queued commit or queue a new task.");
                }
                ui.label(&r.task);
                help(ui, format!("{} / {} · {}", r.root, r.branch, short(&r.head)));
                if !r.test.is_empty() {
                    ui.monospace(&r.test);
                }
                if let Some(job) = self.running.get(&r.id) {
                    code(ui, &job.live.latest());
                }
                ui.separator();
            });
        }
        if let Some(id) = cancel {
            self.auto.remove(&id);
            if let Some(job) = self.running.get(&id) {
                job.live.stop();
            } else if let Some(r) = b.runs.iter_mut().find(|r| r.id == id) {
                r.state = "Cancelled".into();
            }
        }
        if let Some(id) = start {
            self.start_job(ui.ctx(), app, b, id);
        }
    }

    pub(super) fn history(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        title(ui, crate::i18n::tr("Sessions"));
        if b.runs.is_empty() {
            help(ui, "Queue a task to record its prompt, response and usage. Interactive terminal history stays private.");
            return;
        }
        let q = &mut self.fleet;
        ui.horizontal_wrapped(|ui| {
            edit(ui, &mut q.query, "Search tasks and responses", 290.);
            let cost: f64 = b.runs.iter().filter_map(|r| r.cost).sum();
            let reported = b.runs.iter().filter(|r| r.cost.is_some()).count();
            if reported > 0 {
                ui.label(format!("Reported cost · ${cost:.4} across {reported} runs"));
            }
        });
        let query = q.query.to_lowercase();
        let mut list = b
            .runs
            .iter()
            .rev()
            .filter(|r| query.is_empty() || r.task.to_lowercase().contains(&query) || r.output.to_lowercase().contains(&query))
            .cloned()
            .collect::<Vec<_>>();
        list.sort_by_key(|r| !b.pins.contains(&format!("run:{}", r.id)));
        egui::ScrollArea::vertical().max_height(180.).id_salt("sessions").show(ui, |ui| {
            for r in &list {
                ui.horizontal(|ui| {
                    pin(ui, b, format!("run:{}", r.id));
                    if ui
                        .selectable_label(
                            q.selected == Some(r.id),
                            format!("{} · {} · {}", r.kind().title(), r.state, r.task.chars().take(35).collect::<String>()),
                        )
                        .clicked()
                    {
                        q.selected = Some(r.id);
                    }
                    if ui.selectable_label(q.other == Some(r.id), "Compare").clicked() {
                        q.other = if q.other == Some(r.id) { None } else { Some(r.id) };
                    }
                });
            }
        });
        let Some(run) = list.iter().find(|r| Some(r.id) == q.selected).or(list.first()) else { return };
        let other = list.iter().find(|r| Some(r.id) == q.other && r.id != run.id);
        pad(ui);
        if let Some(other) = other {
            ui.columns(2, |columns| {
                session(&mut columns[0], run);
                session(&mut columns[1], other);
            });
            if run.root == s.root_path
                && other.root == run.root
                && !other.result_head.is_empty()
                && !run.result_head.is_empty()
                && ui.button("Compare results").clicked()
            {
                app.open_tool(Box::new(tools::compare::CompareWindow::new(run.revision(), Some(other.revision()))));
                self.open = false;
            }
        } else {
            session(ui, run);
        }
        ui.horizontal_wrapped(|ui| {
            if !run.result_head.is_empty() && run.root == s.root_path {
                let button = egui::Button::new(tr("Review changes"));
                if ui.add_enabled(!run.no_changes, button).on_hover_text(tr("Compare what this task changed")).clicked() {
                    app.open_tool(Box::new(tools::compare::CompareWindow::new(run.base().to_string(), Some(run.revision()))));
                    self.open = false;
                }
            }
            if ui
                .add_enabled(Path::new(&run.folder).is_dir() && !app.has_unsaved_editor() && app.idle(), egui::Button::new("Open worktree"))
                .clicked()
            {
                app.open(run.folder.clone().into());
                self.open = false;
            }
            let deletable = !matches!(run.state.as_str(), "Queued" | "Running")
                && !b.runs.iter().any(|v| v.state == "Queued" && v.depends == Some(run.id));
            let removal = tr("Removes this record. The worktree and branch stay.");
            if q.delete_armed == Some(run.id) {
                if ui.add_enabled(deletable, egui::Button::new(tr("Delete"))).on_hover_text(removal).clicked() {
                    b.runs.retain(|r| r.id != run.id);
                    b.pins.remove(&format!("run:{}", run.id));
                    q.delete_armed = None;
                    q.selected = None;
                }
                if ui.button(tr("Cancel")).clicked() {
                    q.delete_armed = None;
                }
            } else if ui.add_enabled(deletable, egui::Button::new(tr("Delete from history…"))).on_hover_text(removal).clicked() {
                q.delete_armed = Some(run.id);
            }
            if ui.button("Use task again").clicked() {
                q.prompt = run.task.clone();
                q.kind = run.kind();
                self.page = Page::Queue;
            }
            if ui
                .add_enabled(
                    !run.result_head.is_empty()
                        && run.root == s.root_path
                        && q.manual_review.is_none()
                        && !app.settings.assistant_model.is_empty(),
                    egui::Button::new("Review locally"),
                )
                .clicked()
            {
                let task = run.clone();
                let model = app.settings.assistant_model.clone();
                q.manual_review = Some((
                    run.id,
                    Task::spawn(ui.ctx(), move || jobs::review(Path::new(&task.folder), task.base(), &task.revision(), &task.task, &model)),
                ));
            }
        });
        if !run.result_head.is_empty() && run.root == s.root_path {
            edit(ui, &mut q.reply, "Request a revision in this worktree", ui.available_width());
            if widgets::primary_button(
                ui,
                "Queue revision",
                !q.reply.trim().is_empty() && !q.reply.trim_start().starts_with('-') && q.reply.len() < 28000,
            )
            .clicked()
            {
                let id = next_id(b);
                b.runs.push(Run {
                    id,
                    root: run.root.clone(),
                    agent: run.agent.clone(),
                    head: run.result_head.clone(),
                    branch: run.branch.clone(),
                    folder: run.folder.clone(),
                    task: std::mem::take(&mut q.reply),
                    state: "Queued".into(),
                    work_branch: run.work_branch.clone(),
                    followup: true,
                    session: run.session.clone(),
                    test: run.test.clone(),
                    auto_review: run.auto_review,
                    model: run.model.clone(),
                    force: run.force,
                    goal: if run.goal.is_empty() { run.task.clone() } else { run.goal.clone() },
                    ..Default::default()
                });
                self.page = Page::Queue;
            }
        }
    }
}
fn session(ui: &mut Ui, r: &Run) {
    ui.push_id(r.id, |ui| {
        ui.heading(r.kind().title());
        help(ui, format!("{}  ·  {} → {}", r.branch, short(&r.head), short(&r.result_head)));
        ui.label(&r.task);
        if r.started > 0 {
            help(
                ui,
                format!(
                    "{} · {}s",
                    nicegit_core::snapshots::iso_time(r.started * 1000),
                    if r.ended > 0 { r.ended } else { now() }.saturating_sub(r.started)
                ),
            );
        }
        if r.no_changes {
            badge(ui, tr("No changes"), false);
        } else if r.files > 0 {
            help(ui, tr_fmt!("Files changed: {files} · +{added} −{removed}", files = r.files, added = r.added, removed = r.removed));
        }
        if !r.denied.is_empty() {
            let warning = theme::of(ui).warning;
            ui.colored_label(warning, tr_fmt!("Not allowed to use: {tools}", tools = r.denied.join(", ")));
        }
        if r.input.is_some() || r.output_tokens.is_some() {
            let count = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
            ui.label(tr_fmt!(
                "{input} in ({cached} cached) · {output} out",
                input = count(r.input),
                cached = count(r.cached),
                output = count(r.output_tokens)
            ));
        }
        help(ui, r.cost.map(|v| format!("${v:.4}")).unwrap_or_else(|| "Cost not reported".into()));
        if !r.output.is_empty() {
            code(ui, &r.output);
        }
        if !r.test_result.is_empty() {
            ui.label(&r.test_result);
        }
        if !r.review.is_empty() {
            ui.label(&r.review);
        }
    });
}

fn batch(repos: Vec<Arc<Snapshot>>, pull: bool) -> String {
    let git = GitClient::new();
    let mut results = vec![];
    for s in repos {
        let root = Path::new(&s.root_path);
        let action = || -> nicegit_core::Result<()> {
            if pull {
                git.require_checkout(&s.current_branch, s.head_hash.as_deref(), "pull", root)?;
                if s.upstream.is_none() || !git.load_status(root)?.is_empty() {
                    return Err(nicegit_core::GitError::failed("pull", "Skipped dirty or untracked branch."));
                }
                let strategy = git.configured_pull_strategy(&s.current_branch, root)?;
                git.pull(&s, strategy, root)?;
            } else {
                for remote in &s.remotes {
                    if let Some(addresses) = s.remote_fetch_addresses.get(remote) {
                        git.fetch_remote(remote, addresses, root)?;
                    }
                }
            }
            Ok(())
        };
        results.push(format!("{} · {}", s.name, action().map(|_| "Done".into()).unwrap_or_else(|e| e.to_string())));
    }
    results.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_force_is_off_and_chaining_is_on_by_default() {
        let fleet = Fleet::default();
        assert!(!fleet.force, "Cursor only suggests edits unless the person turns this on");
        assert!(!fleet.unchained, "a task that depends on another starts from its result by default");
        assert!(!Run::default().force);
        assert!(!Run::default().chain);
    }
}
