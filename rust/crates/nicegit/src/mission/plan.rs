use super::*;
use nicegit_core::snapshots;
#[derive(Clone)]
struct Moment {
    time: u64,
    id: String,
    what: String,
    kind: &'static str,
}
type Read<T> = Option<Task<Result<T, String>>>;
#[derive(Default)]
pub(super) struct Planner {
    branches: Vec<(String, String)>,
    filter: String,
    trial: Read<core::Trial>,
    trial_head: Option<String>,
    command: String,
    test: Read<(bool, String)>,
    test_live: Live,
    log: Read<Vec<Moment>>,
    selected: Option<Moment>,
    name: String,
    selected_diff: Read<String>,
}
impl Drop for Planner {
    fn drop(&mut self) {
        self.test_live.stop();
    }
}

fn timeline(path: &Path) -> Result<Vec<Moment>, String> {
    let g = GitClient::new();
    let mut list = vec![];
    if g.checkout_state(path).map_err(|e| e.to_string())?.head_hash.is_some() {
        let out = g.run(&["log", "-g", "-200", "--date=unix", "--format=%H%x00%gd%x00%gs%x00", "HEAD"], path).map_err(|e| e.to_string())?;
        for row in out.split('\0').collect::<Vec<_>>().as_chunks::<3>().0 {
            let time = row[1].rsplit_once("@{").and_then(|(_, t)| t.trim_end_matches('}').parse::<u64>().ok()).unwrap_or_default();
            let kind = match row[2].split(':').next().unwrap_or_default() {
                "checkout" => "Switch",
                "reset" => "Reset",
                "merge" => "Merge",
                _ => "HEAD",
            };
            list.push(Moment { time: time * 1000, id: row[0].trim().into(), what: row[2].into(), kind });
        }
    }
    for snap in snapshots::list_snapshots(&g, path).map_err(|e| e.to_string())? {
        list.push(Moment { time: snap.time, id: snap.commit, what: "Working files".into(), kind: "Snapshot" });
    }
    list.sort_by_key(|m| std::cmp::Reverse(m.time));
    Ok(list)
}
impl Mission {
    pub(super) fn simulation(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot) {
        title(ui, crate::i18n::tr("Merge simulator"));
        help(ui,"Select local branches in the order you want to combine them. Only committed work is included. Your checkout and index stay untouched.");
        let c = ui::reading_colors(ui);
        let p = &mut self.plan;
        edit(ui, &mut p.filter, crate::i18n::tr("Filter branches"), ui.available_width());
        let mut dirty = false;
        let mut candidates = s
            .branches
            .iter()
            .filter(|r| !r.is_remote && !r.is_current && r.name.to_lowercase().contains(&p.filter.to_lowercase()))
            .collect::<Vec<_>>();
        candidates.sort_by_key(|r| !b.pins.contains(&format!("{}\0{}", s.root_path, r.full_ref())));
        egui::ScrollArea::vertical().id_salt("sources").max_height(158.).show_rows(ui, 30., candidates.len(), |ui, rows| {
            for index in rows {
                let br = candidates[index];
                let mut selected = p.branches.iter().any(|(n, _)| *n == br.name);
                ui.horizontal(|ui| {
                    let key = format!("{}\0{}", s.root_path, br.full_ref());
                    let pinned = b.pins.contains(&key);
                    if ui.selectable_label(pinned, icon::PUSH_PIN).on_hover_text("Pin branch").clicked() {
                        if pinned {
                            b.pins.remove(&key);
                        } else {
                            b.pins.insert(key);
                        }
                    }
                    if ui.checkbox(&mut selected, &br.name).changed() {
                        if selected {
                            p.branches.push((br.name.clone(), br.tip.clone()));
                        } else {
                            p.branches.retain(|(n, _)| *n != br.name);
                        }
                        dirty = true;
                    }
                    help(ui, short(&br.tip));
                    line(ui, &br.subject);
                });
            }
        });
        if candidates.is_empty() {
            help(ui, "No other local branches match.");
        }
        pad(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&s.current_branch).color(c.accent).strong());
            for (n, _) in &p.branches {
                ui.label(icon::ARROW_RIGHT);
                ui.strong(n);
            }
        });
        let stale = p.branches.iter().any(|(n, id)| !s.branches.iter().any(|br| !br.is_remote && br.name == *n && br.tip == *id));
        if stale {
            ui.colored_label(c.warning, "A branch moved. Clear the selection and choose again.");
        }
        let busy = p.test.as_ref().is_some_and(|t| t.peek().is_none());
        ui.horizontal_wrapped(|ui| {
            if widgets::primary_button(ui, crate::i18n::tr("Simulate"), !stale && !p.branches.is_empty() && s.head_hash.is_some() && !busy)
                .clicked()
            {
                let path = PathBuf::from(&s.root_path);
                let head = s.head_hash.clone().unwrap_or_default();
                let branches = p.branches.clone();
                p.trial_head = Some(head.clone());
                p.trial = Some(Task::spawn(ui.ctx(), move || core::simulate(&path, &head, &branches).map_err(|e| e.to_string())));
                p.test = None;
            }
            if ui.add_enabled(!busy, egui::Button::new(crate::i18n::tr("Clear"))).clicked() {
                p.branches.clear();
                dirty = true;
            }
            if p.branches.len() == 1 && ui.button("Compare branch…").clicked() {
                let (name, tip) = &p.branches[0];
                app.open_tool(Box::new(tools::branch_compare::BranchCompareWindow::new(
                    name.clone(),
                    tip.clone(),
                    s.current_branch.clone(),
                )));
                self.open = false;
            }
        });
        if dirty || p.trial_head != s.head_hash || stale {
            p.trial = None;
            if !busy {
                p.test = None;
            }
        }
        let mut reorder = None;
        if let Some(task) = p.trial.as_mut() {
            match task.get() {
                None => {
                    ui.spinner();
                }
                Some(Err(e)) => {
                    ui.colored_label(c.warning, e);
                }
                Some(Ok(result)) => {
                    for (name, paths) in &result.steps {
                        ui.horizontal(|ui| {
                            badge(ui, if paths.is_empty() { "Clean" } else { "Conflicts" }, paths.is_empty());
                            ui.label(name);
                        });
                        for path in paths {
                            ui.monospace(path);
                        }
                    }
                    if !result.suggested.is_empty() {
                        help(ui, "This order completed more steps before a conflict.");
                        if ui.button(result.suggested.join(" → ")).clicked() {
                            reorder = Some(result.suggested.clone());
                        }
                    }
                    if result.clean() {
                        ui.label(format!("{} changed files · {}", result.changed, short(&result.commit)));
                        help(ui,"Run your command on the combined files in a temporary worktree. It runs with your account permissions and can change files outside that folder.");
                        if edit(ui, &mut p.command, crate::i18n::tr("Test command"), ui.available_width()).changed() && !busy {
                            p.test = None;
                        }
                        if ui
                            .add_enabled(!busy && !p.command.trim().is_empty(), egui::Button::new(crate::i18n::tr("Run combined tests")))
                            .clicked()
                        {
                            let result = result.clone();
                            let path = PathBuf::from(&s.root_path);
                            let cmd = p.command.clone();
                            p.test_live = Live::default();
                            let live = p.test_live.clone();
                            p.test = Some(Task::spawn(ui.ctx(), move || {
                                core::test_trial(&path, &result, |trial| jobs::shell(&cmd, trial, 0, live)).map_err(|e| e.to_string())?
                            }));
                        }
                    } else {
                        help(ui, "Stopped at the first conflict. Remaining branches are untested.");
                    }
                }
            }
        }
        if let Some(order) = reorder {
            p.branches.sort_by_key(|(n, _)| order.iter().position(|x| x == n));
            p.trial = None;
        }
        if let Some(task) = p.test.as_mut() {
            match task.get() {
                None => {
                    if ui.button("Stop tests").clicked() {
                        p.test_live.stop();
                    }
                    code(ui, &p.test_live.latest());
                }
                Some(Ok((ok, text))) => {
                    badge(ui, if *ok { "Tests passed" } else { "Tests failed" }, *ok);
                    code(ui, text);
                }
                Some(Err(e)) => {
                    ui.colored_label(c.warning, e);
                }
            }
        }
    }
    pub(super) fn timeline(&mut self, ui: &mut Ui, app: &mut NiceGitApp, b: &mut Book, s: &Snapshot, changed: bool) {
        let p = &mut self.plan;
        let c = ui::reading_colors(ui);
        ui.horizontal_wrapped(|ui| {
            title(ui, crate::i18n::tr("Time Machine"));
            if ui.button(crate::i18n::tr("Refresh")).clicked() {
                p.log = None;
            }
            if ui.button(crate::i18n::tr("Restore files…")).clicked() {
                app.open_tool(Box::new(tools::snapshots::SnapshotsWindow::new()));
                self.open = false;
            }
            if ui.button("Reflog…").clicked() {
                app.open_tool(Box::new(tools::reflog::ReflogWindow::new()));
                self.open = false;
            }
        });
        help(ui, "HEAD movements, agent results and file snapshots. Select a point to compare it with HEAD or create a recovery branch.");
        if changed || p.log.is_none() {
            let dir = PathBuf::from(&s.root_path);
            let runs = b
                .runs
                .iter()
                .filter(|r| r.root == s.root_path && !r.result_head.is_empty())
                .map(|r| Moment { time: r.ended * 1000, id: r.result_head.clone(), what: r.task.chars().take(80).collect(), kind: "Agent" })
                .collect::<Vec<_>>();
            p.log = Some(Task::spawn(ui.ctx(), move || {
                let mut rows = timeline(&dir)?;
                rows.extend(runs);
                rows.sort_by_key(|m| std::cmp::Reverse(m.time));
                Ok(rows)
            }));
        }
        let Some(result) = p.log.as_mut().and_then(Task::get) else {
            ui.spinner();
            return;
        };
        let rows = match result {
            Err(e) => {
                ui.colored_label(c.warning, e);
                return;
            }
            Ok(rows) => rows,
        };
        if rows.is_empty() {
            help(ui, "Make a commit or a snapshot to start the timeline.");
        }
        let mut choose = None;
        egui::ScrollArea::vertical().max_height(290.).id_salt("timeline").show_rows(ui, 33., rows.len(), |ui, range| {
            for i in range {
                let item = &rows[i];
                let selected = p.selected.as_ref().is_some_and(|v| v.time == item.time && v.id == item.id);
                ui.horizontal(|ui| {
                    let date = snapshots::iso_time(item.time);
                    ui.label(RichText::new(date.chars().take(16).collect::<String>()).small().monospace().color(c.muted));
                    ui.label(RichText::new(item.kind).color(c.accent));
                    if ui
                        .add(egui::Button::selectable(selected, format!("{}  {}", short(&item.id), item.what)).truncate())
                        .on_hover_text(&item.what)
                        .clicked()
                    {
                        choose = Some(item.clone());
                    }
                });
            }
        });
        if let Some(item) = choose {
            let id = item.id.clone();
            let path = PathBuf::from(&s.root_path);
            let head = s.head_hash.clone();
            p.selected_diff = Some(Task::spawn(ui.ctx(), move || {
                let git = GitClient::new();
                if let Some(head) = head {
                    git.run(&["diff", "--no-ext-diff", "--no-textconv", "--stat=90,50,80", &head, &id], &path).map_err(|e| e.to_string())
                } else {
                    git.run(&["ls-tree", "--name-only", &id], &path).map_err(|e| e.to_string())
                }
            }));
            p.name = format!("recovery/{}", short(&item.id));
            p.selected = Some(item);
        }
        if let Some(item) = &p.selected {
            pad(ui);
            ui.strong(&item.what);
            if let Some(r) = p.selected_diff.as_mut().and_then(Task::get) {
                match r {
                    Ok(text) if text.is_empty() => help(ui, "Same tree as HEAD"),
                    Ok(text) | Err(text) => code(ui, text),
                }
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(head) = &s.head_hash {
                    if ui.button(crate::i18n::tr("Full diff…")).clicked() {
                        app.open_tool(Box::new(tools::compare::CompareWindow::new(head.clone(), Some(item.id.clone()))));
                        self.open = false;
                    }
                }
                edit(ui, &mut p.name, crate::i18n::tr("Recovery branch"), 224.);
                if widgets::primary_button(ui, crate::i18n::tr("Create branch"), app.idle() && !p.name.trim().is_empty()).clicked() {
                    let id = item.id.clone();
                    let name = p.name.clone();
                    app.act("Create recovery branch", move |git, dir| {
                        git.create_branch_at(&name, &id, dir)?;
                        Ok(Some(format!("Created {name} without switching branches.")))
                    });
                }
            });
        }
    }
}
