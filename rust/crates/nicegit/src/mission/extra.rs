use super::*;
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    port: u16,
    commands: [String; 5],
    file: String,
}
struct Process {
    live: Live,
    task: Task<Result<(bool, String), String>>,
}
impl Drop for Process {
    fn drop(&mut self) {
        self.live.stop();
    }
}
#[derive(Default)]
pub(super) struct Extra {
    processes: BTreeMap<(String, usize), Process>,
    outputs: BTreeMap<(String, usize), String>,
    confirm: Option<usize>,
    version: String,
    notes: String,
    base: String,
    read: Option<Task<Result<String, String>>>,
    manifest: String,
    lesson: usize,
    answer: Option<bool>,
    mode: usize,
    step: usize,
}
impl Extra {
    pub fn reset(&mut self) {
        let processes = std::mem::take(&mut self.processes);
        let outputs = std::mem::take(&mut self.outputs);
        *self = Self { processes, outputs, ..Default::default() };
    }
    pub fn poll(&mut self, ctx: &Context, _app: &mut NiceGitApp, b: &mut Book) {
        if self.processes.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(600));
        let mut done = vec![];
        for (k, p) in &mut self.processes {
            if let Some(value) = p.task.get() {
                let (passed, text) = value.clone().unwrap_or_else(|e| (false, e));
                let state = if passed { "Passed" } else { "Stopped or failed" };
                b.announce(format!("{} · {} · {state}", k.0, STEPS[k.1]));
                self.outputs.insert(k.clone(), format!("{state}\n{}", text.chars().take(20000).collect::<String>()));
                done.push(k.clone());
            }
        }
        for k in done {
            self.processes.remove(&k);
        }
    }
}
const STEPS: [&str; 5] = ["Setup", "Install", "Build", "Test", "Start server"];
fn bump(value: &str, index: usize) -> Option<String> {
    let parts = value.trim().trim_start_matches('v').split('.').map(|s| s.parse::<u32>()).collect::<Result<Vec<_>, _>>().ok()?;
    if parts.len() != 3 {
        return None;
    }
    let mut v = parts;
    v[index] = v[index].checked_add(1)?;
    for val in v.iter_mut().skip(index + 1) {
        *val = 0;
    }
    Some(format!("v{}.{}.{}", v[0], v[1], v[2]))
}
impl Mission {
    pub(super) fn environment(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        let state = &mut self.extra;
        let root = &s.root_path;
        title(ui, crate::i18n::tr("Worktree environment"));
        help(ui, root);
        let e = b.env.entry(root.clone()).or_default();
        ui.horizontal(|ui| {
            ui.label("PORT");
            ui.add(egui::DragValue::new(&mut e.port).range(0..=65535));
            help(ui, "0 inherits your environment");
        });
        help(ui, "Commands are stored locally as plain text. They run with your account permissions. Do not include secrets.");
        for (i, step) in STEPS.iter().enumerate() {
            let k = (root.clone(), i);
            ui.push_id(i, |ui| {
                pad(ui);
                ui.strong(*step);
                ui.horizontal(|ui| {
                    let running = state.processes.contains_key(&k);
                    let response = edit(ui, &mut e.commands[i], "Command", ui.available_width() - 90.);
                    if response.changed() {
                        state.confirm = None;
                    }
                    if running {
                        if ui.button("Stop").clicked() {
                            state.processes[&k].live.stop();
                        }
                    } else if ui
                        .add_enabled(!e.commands[i].trim().is_empty() && app.idle() && !app.has_unsaved_editor(), egui::Button::new("Run…"))
                        .clicked()
                    {
                        state.confirm = Some(i);
                    }
                });
                if state.confirm == Some(i) {
                    ui.monospace(format!("{}\n{}", root, e.commands[i]));
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, crate::i18n::tr("Run command"), app.idle() && !app.has_unsaved_editor()).clicked() {
                            let dir = PathBuf::from(root);
                            let cmd = e.commands[i].clone();
                            let port = e.port;
                            let live = Live::default();
                            let monitor = live.clone();
                            let task = Task::spawn(ui.ctx(), move || jobs::shell(&cmd, &dir, port, monitor));
                            state.processes.insert(k.clone(), Process { task, live });
                            state.confirm = None;
                        }
                        if ui.button(crate::i18n::tr("Cancel")).clicked() {
                            state.confirm = None;
                        }
                    });
                }
                if let Some(proc) = state.processes.get(&k) {
                    ui.spinner();
                    code(ui, &proc.live.latest());
                } else if let Some(output) = state.outputs.get(&k) {
                    ui.collapsing(output.lines().next().unwrap_or_default(), |ui| code(ui, output));
                }
            });
        }
        pad(ui);
        ui.horizontal_wrapped(|ui| {
            if ui.button(crate::i18n::tr("Terminal")).clicked() {
                if app.terminal.is_none() {
                    app.toggle_terminal(ui.ctx());
                }
                self.open = false;
            }
            edit(ui, &mut e.file, "File to edit", 240.);
            if ui
                .add_enabled(app.idle() && nicegit_core::snapshots::is_safe_relative_path(&e.file), egui::Button::new("Open editor"))
                .clicked()
            {
                app.open_tool(Box::new(tools::editor::EditorWindow::new(root.into(), e.file.clone())));
                self.open = false;
            }
        });
    }
    pub(super) fn release(&mut self, ui: &mut Ui, app: &mut NiceGitApp, s: &Snapshot) {
        let state = &mut self.extra;
        if state.manifest.is_empty() {
            state.manifest = "Cargo.toml".into();
        }
        title(ui, crate::i18n::tr("Prepare a release"));
        help(
            ui,
            "Choose a starting tag and draft release notes from the commits up to HEAD. Review the version in your editor before tagging.",
        );
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("from tag")
                .selected_text(if state.base.is_empty() { "Latest reachable tag" } else { &state.base })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.base, String::new(), "Latest reachable tag");
                    for tag in &s.tags {
                        ui.selectable_value(&mut state.base, tag.clone(), tag);
                    }
                });
            if ui.add_enabled(s.head_hash.is_some() && state.read.is_none(), egui::Button::new(crate::i18n::tr("Draft notes"))).clicked() {
                let dir = PathBuf::from(&s.root_path);
                let head = s.head_hash.clone().unwrap_or_default();
                let base = state.base.clone();
                state.read = Some(Task::spawn(ui.ctx(), move || {
                    let g = GitClient::new();
                    let tag = if base.is_empty() {
                        g.run(&["describe", "--abbrev=0", "--tags", &head], &dir).unwrap_or_default().trim().to_owned()
                    } else {
                        base
                    };
                    let range = if tag.is_empty() { head } else { format!("refs/tags/{tag}..{head}") };
                    g.run(&["log", "--format=- %s (%h)", "--no-merges", "-200", &range, "--"], &dir).map_err(|e| e.to_string())
                }));
            }
        });
        if let Some(read) = &mut state.read {
            if let Some(result) = read.get() {
                match result {
                    Ok(text) => state.notes.clone_from(text),
                    Err(e) => self.notice = e.clone(),
                }
                state.read = None;
            } else {
                ui.spinner();
            }
        }
        ui.horizontal_wrapped(|ui| {
            edit(ui, &mut state.version, "Version · v1.0.0", 190.);
            for (i, label) in ["Major", "Minor", "Patch"].iter().enumerate() {
                if let Some(next) = bump(if state.base.is_empty() { &state.version } else { &state.base }, i) {
                    if ui.button(format!("{label} {next}")).clicked() {
                        state.version = next;
                    }
                }
            }
        });
        note(ui, &mut state.notes, "Release notes", 8);
        ui.horizontal_wrapped(|ui| {
            if ui.button(crate::i18n::tr("Copy changelog")).clicked() {
                ui.ctx().copy_text(format!("## {}\n\n{}", state.version, state.notes));
            }
            if ui
                .add_enabled(
                    app.idle() && !app.has_unsaved_editor() && !state.notes.is_empty(),
                    egui::Button::new(crate::i18n::tr("Preview changelog…")),
                )
                .clicked()
            {
                match tools::editor::EditorWindow::release_draft(
                    s.root_path.clone().into(),
                    "CHANGELOG.md".into(),
                    &state.version,
                    Some(&state.notes),
                ) {
                    Ok(window) => {
                        app.open_tool(Box::new(window));
                        self.open = false;
                    }
                    Err(e) => self.notice = e,
                }
            }
            if ui.button(crate::i18n::tr("Ask AI")).clicked() {
                app.ask_about(format!("Draft release notes for {}\n{}", state.version, state.notes));
                self.open = false;
            }
            if ui
                .add_enabled(
                    !state.version.trim().is_empty()
                        && app.idle()
                        && s.head_hash.is_some()
                        && s.status.is_empty()
                        && !app.has_unsaved_editor(),
                    egui::Button::new(crate::i18n::tr("Review tag…")),
                )
                .clicked()
            {
                let mut dialog = ui::dialogs::Dialog::new_tag(s.head_hash.clone().unwrap(), s);
                if let ui::dialogs::Dialog::Input { value, second, .. } = &mut dialog {
                    value.clone_from(&state.version);
                    second.clone_from(&state.notes);
                }
                app.dialog = Some(dialog);
                self.open = false;
            }
        });
        if !s.status.is_empty() {
            help(ui, "Commit the release files before creating the tag.");
        }
        pad(ui);
        ui.horizontal_wrapped(|ui| {
            edit(ui, &mut state.manifest, "Manifest or changelog path", 260.);
            if ui
                .add_enabled(
                    app.idle() && !app.has_unsaved_editor() && nicegit_core::snapshots::is_safe_relative_path(&state.manifest),
                    egui::Button::new(crate::i18n::tr("Preview version bump…")),
                )
                .clicked()
            {
                match tools::editor::EditorWindow::release_draft(s.root_path.clone().into(), state.manifest.clone(), &state.version, None) {
                    Ok(window) => {
                        app.open_tool(Box::new(window));
                        self.open = false;
                    }
                    Err(e) => self.notice = e,
                }
            }
            if ui
                .add_enabled(app.idle() && nicegit_core::snapshots::is_safe_relative_path(&state.manifest), egui::Button::new("Edit file…"))
                .clicked()
            {
                app.open_tool(Box::new(tools::editor::EditorWindow::new(s.root_path.clone().into(), state.manifest.clone())));
                self.open = false;
            }
        });
    }
    pub(super) fn guide(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        title(ui, crate::i18n::tr("Git guide"));
        ui.checkbox(&mut b.guided, crate::i18n::tr("Guided mode · simplify the workspace"));
        let c = ui::reading_colors(ui);
        pad(ui);
        ui.heading(crate::i18n::tr("What should I do next?"));
        let (hint, action) = if s.operation.is_some() || s.status.iter().any(|f| f.kind == StatusKind::Conflicted) {
            ("Open each conflicting file. Choose or edit the result, stage it, then continue the operation.", Page::Review)
        } else if s.staged_count() > 0 {
            ("Check the staged changes. Write a summary and commit to save them locally.", Page::Review)
        } else if !s.status.is_empty() {
            ("Choose related changes and group them into a small commit.", Page::Composer)
        } else if s.behind.unwrap_or(0) > 0 {
            ("Your remote has changes. Inspect the history before pulling.", Page::Timeline)
        } else if s.ahead.unwrap_or(0) > 0 {
            ("Your commits are local. Verify the destination, then use Push to share them.", Page::Dashboard)
        } else if s.upstream.is_none() {
            ("This branch has no tracking branch. Add a remote or use Publish to share.", Page::Dashboard)
        } else {
            ("Your working files are clean. Fetch to check for new remote changes.", Page::Dashboard)
        };
        ui.label(hint);
        if ui.button(crate::i18n::tr("Show me")).clicked() {
            self.page = action;
        }
        if let Some(notice) = &app.notice {
            ui.label(&notice.text);
            let error = &notice.text;
            if crate::app::blocked_by_local_changes(error) || crate::app::blocked_by_unstaged_changes(error) {
                help(ui, "Save your edits in a commit or a stash before changing checkouts.");
            } else if crate::app::push_needs_pull(error) {
                help(ui, "Fetch and compare the incoming commits before retrying Push.");
            } else if let Some(reason) = crate::app::remote_problem(error) {
                help(ui, reason);
            }
            if ui.button("Explain this message…").clicked() {
                app.ask_about(format!(
                    "Explain this Git message, suggest a safe next step and how to undo it. Do not run commands.\n{error}"
                ));
                self.open = false;
            }
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(up) = &s.upstream {
                ui.strong(&s.current_branch);
                ui.label(format!("↑ {}    ↓ {}", s.ahead.unwrap_or_default(), s.behind.unwrap_or_default()));
                ui.strong(up);
            } else {
                ui.label(format!("{} · local", s.current_branch));
            }
        });
        pad(ui);
        ui.heading(crate::i18n::tr("See the operation"));
        let state = &mut self.extra;
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["Merge", "Rebase", "Reset", "Cherry-pick"].iter().enumerate() {
                if ui.selectable_value(&mut state.mode, i, *label).changed() {
                    state.step = 0;
                }
            }
            if ui.button(crate::i18n::tr("Next step")).clicked() {
                state.step = (state.step + 1) % 3;
            }
        });
        let step = state.step;
        let mode = state.mode;
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 121.), egui::Sense::hover());
        let pos = |x: f32, y: f32| egui::pos2(r.left() + 24. + x * (r.width() - 75.) / 5., r.top() + y);
        let painter = ui.painter();
        let a = pos(0., 30.);
        let b1 = pos(1., 30.);
        let d = pos(2., 30.);
        let x = pos(2., 88.);
        let y = pos(3., 88.);
        let fade = ui.ctx().animate_bool_with_time(
            ui.scope_id().with(("op", mode)),
            step == 2,
            if app.settings.reduce_motion { 0. } else { 0.24 },
        );
        let edge = |u, v, col| {
            painter.line_segment([u, v], egui::Stroke::new(2.5, col));
        };
        let node = |pt, label: &str, col| {
            painter.circle_filled(pt, 13., col);
            painter.text(pt, egui::Align2::CENTER_CENTER, label, theme::strong(12.), c.accent_text);
        };
        edge(a, b1, c.accent);
        edge(b1, d, c.accent);
        if mode != 2 {
            edge(b1, x, c.warning);
            edge(x, y, c.warning);
            node(x, "X", c.warning);
            node(y, "Y", c.warning);
        }
        node(a, "A", c.accent);
        node(b1, "B", c.accent);
        node(d, "C", c.accent);
        let mut tip = if mode == 1 { y } else { d };
        if step == 2 {
            let end = pos(4., 30.);
            let new = c.accent.gamma_multiply(fade);
            match mode {
                0 => {
                    edge(d, end, new);
                    edge(y, end, new);
                    node(end, "M", new);
                    tip = end;
                }
                1 => {
                    let n = pos(3., 30.);
                    edge(d, n, new);
                    edge(n, end, new);
                    node(n, "X′", new);
                    node(end, "Y′", new);
                    tip = end;
                }
                2 => tip = b1,
                _ => {
                    edge(d, end, new);
                    node(end, "Y′", new);
                    tip = end;
                }
            }
        }
        painter.text(tip + egui::vec2(18., 0.), egui::Align2::LEFT_CENTER, "HEAD", theme::strong(13.), c.accent);
        let hints = [
            ["Two branches share B.", "Join Y into C.", "M keeps both histories."],
            ["Work ends at Y.", "Replay X and Y after C.", "New commits get new IDs."],
            ["The branch points at C.", "Choose B. Hard reset can overwrite edits.", "HEAD returns to B. C remains in the reflog."],
            ["Keep the current branch at C.", "Select only the change in Y.", "A copy of Y follows C. X stays behind."],
        ];
        ui.label(format!("{}/3   {}", step + 1, hints[mode][step]));
        pad(ui);
        ui.heading(crate::i18n::tr("Conflict practice"));
        let examples = [
            ("Local changes a title. Incoming adds an author. Keep both edits.", ["Discard the local title", "Combine both edits"], 1),
            ("Your tool left conflict markers in the file.", ["Edit and test before staging", "Stage immediately"], 0),
            ("The resolution is staged. The merge is still in progress.", ["Start a new merge", "Continue the current merge"], 1),
        ];
        let (question, answers, correct) = examples[state.lesson];
        ui.label(question);
        ui.horizontal_wrapped(|ui| {
            for (i, a) in answers.iter().enumerate() {
                if ui.button(*a).clicked() {
                    state.answer = Some(i == correct);
                }
            }
        });
        if let Some(ok) = state.answer {
            if ok {
                badge(ui, "Correct", true);
                if ui.button(crate::i18n::tr("Next lesson")).clicked() {
                    state.lesson = (state.lesson + 1) % 3;
                    state.answer = None;
                }
            } else {
                help(ui, "Try again. Preserve the intended edits and finish the operation already in progress.");
            }
        }
    }
    pub(super) fn connect(&mut self, ui: &mut Ui, s: &Snapshot) {
        title(ui, crate::i18n::tr("MCP server"));
        help(ui,"Start from an MCP client over standard input and output. Access is scoped to one repository. No server runs in the background.");
        pad(ui);
        for (name, desc) in [
            ("status", "Changed filenames and branch"),
            ("history", "Last 20 commit subjects"),
            ("branches", "Local branch names and tips"),
            ("worktrees", "Worktree branch and commit IDs"),
        ] {
            ui.horizontal(|ui| {
                ui.monospace(name);
                ui.label(desc);
            });
        }
        let exe = std::env::current_exe().unwrap_or_default();
        let config = format!(
            r#"{{"mcpServers":{{"nicegit":{{"command":{},"args":["--mcp",{}]}}}}}}"#,
            nicegit_core::ai_message::json_string(&exe.to_string_lossy()),
            nicegit_core::ai_message::json_string(&s.root_path)
        );
        pad(ui);
        code(ui, &config);
        if ui.button(crate::i18n::tr("Copy configuration")).clicked() {
            ui.ctx().copy_text(config);
        }
        help(ui, "Choose a client you trust. It can read the listed metadata. No file contents or write operations are exposed.");
    }
}
