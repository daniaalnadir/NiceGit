use super::*;

#[derive(Default, Debug, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Plan {
    names: Vec<String>,
    assignment: BTreeMap<String, usize>,
}
#[derive(Default)]
pub(super) struct Inspect {
    files: Option<Task<Result<Vec<core::Change>, String>>>,
    read_at: Option<std::time::Instant>,
    selected: String,
    only_open: bool,
    line: usize,
    group: usize,
    health: Option<Task<Result<core::Health, String>>>,
    commit: String,
}
fn file_key(scope: &str, file: &str) -> String {
    format!("{scope}\0{file}")
}
fn patch_view(ui: &mut Ui, patch: &str, line: &mut usize) {
    let c = ui::reading_colors(ui);
    let lines = patch.lines().collect::<Vec<_>>();
    egui::ScrollArea::both().id_salt("review lines").max_height(270.).show_rows(ui, 29., lines.len(), |ui, rows| {
        for i in rows {
            let text = lines[i];
            let col = if text.starts_with('+') {
                c.added
            } else if text.starts_with('-') {
                c.removed
            } else if text.starts_with("@@") {
                c.accent
            } else {
                ui.visuals().text_color()
            };
            let text = RichText::new(format!("{:>4}   {}", i + 1, text)).monospace().color(col);
            if ui.add(egui::Button::selectable(*line == i + 1, text).min_size(egui::vec2(10., 22.))).clicked() {
                *line = if *line == i + 1 { 0 } else { i + 1 };
            }
        }
    });
}
impl Mission {
    pub(super) fn health(&mut self, ui: &mut Ui, s: &Snapshot, changed: bool) {
        title(ui, crate::i18n::tr("Repository health"));
        if changed || ui.button(crate::i18n::tr("Refresh")).clicked() {
            let path = PathBuf::from(&s.root_path);
            self.inspect.health = Some(Task::spawn(ui.ctx(), move || core::health(&path).map_err(|e| e.to_string())));
        }
        let Some(result) = self.inspect.health.as_mut().and_then(Task::get) else {
            ui.spinner();
            return;
        };
        let report = match result {
            Ok(r) => r,
            Err(e) => {
                ui.label(e);
                return;
            }
        };
        help(ui, "Review candidates only. Old commit dates do not necessarily mean a worktree is unused.");
        pad(ui);
        ui.heading(crate::i18n::tr("30-day line changes"));
        ui.strong(&report.growth);
        help(ui, "Up to 500 non-merge commits on this branch");
        ui.collapsing(crate::i18n::tr("Git storage"), |ui| code(ui, &report.objects));
        pad(ui);
        ui.heading(format!("Tracked files over 5 MiB · {}", report.large.len()));
        for (bytes, path) in &report.large {
            line(ui, format!("{:.1} MiB    {path}", *bytes as f64 / 1048576.));
        }
        pad(ui);
        ui.heading(format!("Branches older than 90 days · {}", report.stale.len()));
        for name in &report.stale {
            line(ui, name);
        }
        pad(ui);
        ui.heading(format!("Old or unavailable worktrees · {}", report.unused.len()));
        for folder in &report.unused {
            line(ui, folder);
        }
    }

    pub(super) fn review(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot, changed: bool) {
        let compose = self.page == Page::Composer;
        let state = &mut self.inspect;
        let c = ui::reading_colors(ui);
        let stamp = app.repos[app.active].last_load;
        ui.horizontal_wrapped(|ui| {
            title(ui, if compose { crate::i18n::tr("Commit plan") } else { "Review changes" });
            if ui.button(crate::i18n::tr("Refresh")).clicked() {
                state.read_at = None;
            }
            if !compose {
                ui.checkbox(&mut state.only_open, crate::i18n::tr("Unreviewed only"));
            }
        });
        if (changed || state.read_at != Some(stamp)) && state.files.as_ref().is_none_or(|r| r.peek().is_some()) {
            let path = PathBuf::from(&s.root_path);
            state.read_at = Some(stamp);
            state.files = Some(Task::spawn(ui.ctx(), move || core::changes(&path).map_err(|e| e.to_string())));
        }
        let Some(result) = state.files.as_mut().and_then(Task::get) else {
            ui.spinner();
            return;
        };
        let files = match result {
            Ok(files) => files,
            Err(e) => {
                ui.colored_label(c.warning, e);
                return;
            }
        };
        let scope = &self.scope;
        if files.is_empty() {
            help(ui, "No working changes. Open a commit to leave a private note.");
        }
        let plan = b.plans.entry(scope.clone()).or_default();
        if plan.names.is_empty() {
            plan.names.push(String::new());
        }
        if compose {
            help(ui, "Group whole files into proposed commits. Prepare one group at a time, then review and commit it in Changes.");
            ui.horizontal_wrapped(|ui| {
                for i in 0..plan.names.len() {
                    ui.selectable_value(&mut state.group, i, format!("Commit {}", i + 1));
                }
                if ui.button("+").clicked() {
                    state.group = plan.names.len();
                    plan.names.push(String::new());
                }
            });
            state.group = state.group.min(plan.names.len() - 1);
            edit(ui, &mut plan.names[state.group], "Proposed commit summary", ui.available_width());
        } else {
            let count = files.iter().filter(|f| b.reviews.get(&file_key(scope, &f.path)) == Some(&f.signature)).count();
            help(ui, format!("{count} of {} reviewed · file edits reopen the review", files.len()));
            if !files.is_empty() {
                ui.add(egui::ProgressBar::new(count as f32 / files.len() as f32).desired_height(5.));
            }
        }
        let mut drag = None;
        let mut request = None;
        let mut chosen = None;
        egui::ScrollArea::vertical().id_salt("review files").max_height(238.).show(ui, |ui| {
            for file in files {
                let k = file_key(scope, &file.path);
                let mut marked = b.reviews.get(&k) == Some(&file.signature);
                if !compose && marked && state.only_open {
                    continue;
                }
                ui.push_id(&file.path, |ui| {
                    ui.horizontal(|ui| {
                        if compose {
                            let mut include = plan.assignment.get(&file.path) == Some(&state.group);
                            if ui.checkbox(&mut include, "").on_hover_text("Include in this group").changed() {
                                if include {
                                    plan.assignment.insert(file.path.clone(), state.group);
                                } else {
                                    plan.assignment.remove(&file.path);
                                }
                            }
                            if let Some(i) = plan.assignment.get(&file.path) {
                                ui.monospace(format!("#{}", i + 1));
                            }
                        } else if ui.checkbox(&mut marked, "").on_hover_text("Reviewed").changed() {
                            if marked {
                                b.reviews.insert(k, file.signature.clone());
                            } else {
                                b.reviews.remove(&k);
                            }
                        }
                        if file.conflict {
                            badge(ui, "Conflict", false);
                        }
                        if file.staged {
                            help(ui, if file.unstaged { "Partial" } else { "Staged" });
                        }
                        let label = egui::Button::selectable(file.path == state.selected, &file.path)
                            .truncate()
                            .sense(egui::Sense::click_and_drag());
                        let action = ui.add(label);
                        if action.clicked() {
                            chosen = Some(file.path.clone());
                        }
                        if compose && action.dragged() {
                            action.dnd_set_drag_payload(file.path.clone());
                            drag = Some(file.path.clone());
                        }
                    });
                });
            }
        });
        if let Some(path) = chosen {
            state.selected = path;
            state.line = 0;
        }
        if !files.iter().any(|f| f.path == state.selected) {
            state.selected = files.first().map(|f| f.path.clone()).unwrap_or_default();
            state.line = 0;
        }
        if compose {
            if drag.is_some() {
                help(ui, "Drop on a commit below");
            }
            pad(ui);
            ui.heading(crate::i18n::tr("Proposed history"));
            for (i, name) in plan.names.iter().enumerate() {
                let n = files.iter().filter(|f| plan.assignment.get(&f.path) == Some(&i)).count();
                let row = ui.add(
                    egui::Button::selectable(
                        state.group == i,
                        format!("{}   {}   ·   {n} files", i + 1, if name.is_empty() { "Untitled" } else { name }),
                    )
                    .min_size(egui::vec2(ui.available_width(), 32.)),
                );
                if row.clicked() {
                    state.group = i;
                }
                if let Some(path) = row.dnd_release_payload::<String>() {
                    if files.iter().any(|f| f.path == *path) {
                        plan.assignment.insert((*path).clone(), i);
                    }
                }
            }
            let group = files
                .iter()
                .filter(|f| plan.assignment.get(&f.path) == Some(&state.group))
                .map(|f| (f.path.clone(), f.signature.clone()))
                .collect::<Vec<_>>();
            let ready = app.idle()
                && !group.is_empty()
                && !files.iter().any(|f| f.staged || f.conflict)
                && !app.has_unsaved_editor()
                && s.operation.is_none();
            if widgets::primary_button(ui, crate::i18n::tr("Prepare selected group"), ready).clicked() {
                let snap = s.clone();
                let summary = plan.names[state.group].clone();
                app.act("Prepare commit group", move |_, dir| {
                    core::prepare_group(dir, &snap, &group)?;
                    Ok(Some("Group staged. Review it before committing.".into()))
                });
                if app.repos[app.active].draft.is_empty() {
                    app.repos[app.active].draft.summary = summary;
                }
                app.select_working_tree();
                self.open = false;
            }
            if files.iter().any(|f| f.staged) {
                help(ui, "Commit or unstage the current index before preparing a group.");
            }
        }
        if let Some(file) = files.iter().find(|f| f.path == state.selected) {
            pad(ui);
            line(ui, &file.path);
            if !file.symbols.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for symbol in &file.symbols {
                        ui.label(RichText::new(symbol).monospace().color(if symbol.starts_with('+') {
                            c.added
                        } else if symbol.starts_with('−') {
                            c.removed
                        } else {
                            c.accent
                        }));
                    }
                });
                help(ui, "Declaration hints from the patch. Select a line to attach a note.");
            }
            patch_view(ui, &file.patch, &mut state.line);
            let target = if state.line == 0 {
                file_key(scope, &file.path)
            } else {
                format!("{}\0{}\0{}", file_key(scope, &file.path), file.signature, state.line)
            };
            let draft = b.notes.entry(target).or_default();
            note(
                ui,
                draft,
                if state.line == 0 { crate::i18n::tr("Private file note") } else { crate::i18n::tr("Private note on selected patch line") },
                2,
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button(crate::i18n::tr("Ask AI")).clicked() {
                    request = Some(format!("Review {:?}\n{}", file.path, file.patch.chars().take(10000).collect::<String>()));
                }
                if ui.button("Open diff").clicked() && app.idle() {
                    if let Some(entry) = s.status.iter().find(|e| e.path == file.path) {
                        app.select_change(entry.clone(), !file.unstaged);
                        self.open = false;
                    }
                }
            });
        }
        if !compose {
            ui.collapsing("Commit notes", |ui| {
                egui::ComboBox::from_id_salt("note commit")
                    .selected_text(if state.commit.is_empty() { "Choose commit" } else { short(&state.commit) })
                    .show_ui(ui, |ui| {
                        for commit in &s.commits {
                            ui.selectable_value(
                                &mut state.commit,
                                commit.hash.clone(),
                                format!("{} {}", commit.short_hash, commit.subject),
                            );
                        }
                    });
                if !state.commit.is_empty() {
                    note(
                        ui,
                        b.notes.entry(format!("commit\0{}\0{}", s.root_path, state.commit)).or_default(),
                        crate::i18n::tr("Private commit note"),
                        3,
                    );
                }
            });
            ui.collapsing(crate::i18n::tr("Saved notes"), |ui| {
                for (target, text) in b.notes.iter().filter(|(k, v)| {
                    !v.is_empty() && (k.starts_with(&format!("{scope}\0")) || k.starts_with(&format!("commit\0{}\0", s.root_path)))
                }) {
                    help(ui, target.split('\0').skip(2).map(|v| if v.len() == 64 { short(v) } else { v }).collect::<Vec<_>>().join(" · "));
                    ui.label(text);
                    ui.separator();
                }
            });
        }
        if let Some(data) = request {
            app.ask_about(data);
            self.open = false;
        }
    }
}
