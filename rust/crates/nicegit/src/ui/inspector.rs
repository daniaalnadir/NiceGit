use std::hash::{Hash, Hasher};

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::containing::ContainingRefs;
use nicegit_core::line_counts::LineCount;
use nicegit_core::models::short;
use nicegit_core::{GitClient, Snapshot, Stash, StashFile};

use crate::app::{NiceGitApp, Selection};
use crate::i18n::{tr, tr_fmt};
use crate::issue_links::{IssueLinks, Segment};
use crate::ui::history::middle_ellipsis;

/// A commit's signature summary, filled in by a background thread: None while loading.
type SignatureCell = std::sync::Arc<std::sync::Mutex<Option<Option<crate::git_ext::SignatureSummary>>>>;
/// The refs that contain a commit, filled in by a background thread: None while loading, and
/// Some(None) when Git could not say.
type ContainingCell = std::sync::Arc<std::sync::Mutex<Option<Option<ContainingRefs>>>>;
use crate::theme;
use crate::tools::{self, widgets};

impl NiceGitApp {
    /// The inspector for the selected commit or stash, shown in the Changes panel's place.
    pub fn inspector(&mut self, ui: &mut Ui) {
        match self.repo().map(|r| r.selection.clone()) {
            Some(Selection::Commit { .. }) => self.commit_inspector(ui),
            Some(Selection::Stash { .. }) => self.stash_inspector(ui),
            _ => {}
        }
    }

    /// The commit inspector: message, metadata, signature, and changed files.
    fn commit_inspector(&mut self, ui: &mut Ui) {
        let c = theme::of(ui);
        // `file` is the one file a diff shows from the commit; `viewing` the one file view open.
        let Some((hash, file, viewing)) = self.repo().and_then(|r| match &r.selection {
            Selection::Commit { hash, file } => Some((hash.clone(), file.clone(), None)),
            Selection::CommitFile { hash, path } => Some((hash.clone(), None, Some(path.clone()))),
            _ => None,
        }) else {
            return;
        };
        let all_files = self.repo().is_some_and(|r| r.inspector_all_files);
        if all_files {
            self.ensure_commit_tree(&hash);
        }
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let summary = snapshot.commits.iter().find(|c| c.hash == hash).cloned();
        let details = self.repos[self.active].details.as_mut().and_then(|task| task.get().map(|r| r.clone().map_err(|e| e.to_string())));
        let files = self.repo().map(|r| r.commit_files.clone()).unwrap_or_default();
        let signature = self.signature_for(&hash, ui.ctx());
        let containing = self.containing_for(&hash, &snapshot, ui.ctx());
        let links = IssueLinks::new(&self.settings, &snapshot);

        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 12, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(format!("{}  {}", icon::ARROW_LEFT, tr("Changes")))
                    .on_hover_text(tr("Back to the Changes panel (Esc)"))
                    .clicked()
                {
                    self.clear_selection();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(commit) = &summary {
                        let commit = commit.clone();
                        let snapshot = snapshot.clone();
                        let menu = ui.menu_button(RichText::new(icon::DOTS_THREE).size(16.0), |ui| {
                            let can_switch = self.idle() && snapshot.operation.is_none();
                            self.commit_menu(ui, &commit, &snapshot, can_switch);
                        });
                        crate::tools::widgets::name_icon(&menu.response, tr("More actions for this commit"));
                    }
                });
            });
        });
        ui.separator();
        // How tall the panel is, before the scroll area: a long description is held to part of it.
        let panel_height = ui.available_height();
        egui::ScrollArea::vertical().id_salt("inspector").auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 8, bottom: 12 }).show(ui, |ui| {
                match &details {
                    None => widgets::loading(ui, tr("Loading commit…")),
                    Some(Err(error)) => widgets::error(ui, error),
                    Some(Ok(details)) => {
                        let (subject, body) = details
                            .message
                            .split_once('\n')
                            .map(|(s, b)| (s.to_string(), b.trim().to_string()))
                            .unwrap_or((details.message.clone(), String::new()));
                        show_subject(ui, &links, &subject);
                        if !body.is_empty() {
                            ui.add_space(4.0);
                            let hash = summary.as_ref().map(|commit| commit.hash.clone()).unwrap_or_default();
                            commit_description(ui, &body, &hash, panel_height, &links);
                        }
                        if !details.notes.is_empty() {
                            ui.add_space(10.0);
                            // A tinted box sets the notes apart from the message above them.
                            egui::Frame::new().fill(c.subtle_bg).corner_radius(6.0).inner_margin(egui::Margin::symmetric(10, 8)).show(
                                ui,
                                |ui| {
                                    ui.label(RichText::new(tr("Notes")).small().color(c.muted));
                                    ui.add_space(2.0);
                                    ui.label(details.notes.as_str());
                                },
                            );
                        }
                        ui.add_space(10.0);
                        if let Some(commit) = &summary {
                            if !commit.refs.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    for reference in &commit.refs {
                                        let (text, fill) = match reference.strip_prefix("tag: ") {
                                            Some(tag) => (format!("{}  {tag}", icon::TAG), c.tag),
                                            None => (
                                                reference.trim_start_matches("HEAD -> ").to_string(),
                                                if reference.contains('/') { c.remote_branch } else { c.local_branch },
                                            ),
                                        };
                                        // Long names are shortened so each pill stays on one line; the full name shows on hover.
                                        widgets::pill(ui, &middle_ellipsis(&text, 26), fill).on_hover_text(&text);
                                    }
                                });
                                ui.add_space(8.0);
                            }
                        }
                        egui::Grid::new("commit_meta").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                            let caption = |ui: &mut Ui, text: &str| {
                                ui.label(RichText::new(text).small().color(c.muted));
                            };
                            caption(ui, tr("Author"));
                            // Name and email on one line, so the caption beside them lines up with
                            // the name as every other row's does; a narrow panel wraps the email.
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&details.author);
                                ui.label(RichText::new(&details.author_email).small().color(c.muted));
                            });
                            ui.end_row();
                            caption(ui, tr("Date"));
                            ui.label(&details.author_date);
                            ui.end_row();
                            if details.committer != details.author {
                                caption(ui, tr("Committer"));
                                ui.label(format!("{} · {}", details.committer, details.committer_date));
                                ui.end_row();
                            }
                            caption(ui, tr("Commit"));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(short(&details.hash)).monospace());
                                if widgets::icon_button(ui, icon::COPY, tr("Copy the full commit ID"), true).clicked() {
                                    ui.ctx().copy_text(details.hash.clone());
                                }
                            });
                            ui.end_row();
                            if !details.parents.is_empty() {
                                caption(ui, if details.parents.len() > 1 { tr("Parents") } else { tr("Parent") });
                                ui.horizontal(|ui| {
                                    for parent in &details.parents {
                                        if ui.link(RichText::new(short(parent)).monospace()).clicked() {
                                            self.select_commit(parent.clone());
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                            containing_rows(ui, &c, &containing);
                            if let Some((text, color, help)) = &signature {
                                caption(ui, tr("Signature"));
                                let label = ui.label(RichText::new(text).color(*color));
                                if !help.is_empty() {
                                    label.on_hover_text(help);
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
                ui.add_space(14.0);
                // Changed files lists what the commit changed; All files lists its whole tree.
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::selectable(!all_files, tr_fmt!("Changed files ({count})", count = files.len()))).clicked() {
                        self.set_all_files(false);
                    }
                    let all = ui.add(egui::Button::selectable(all_files, tr("All files")));
                    if all.on_hover_text(tr("Every file in this commit's tree")).clicked() {
                        self.set_all_files(true);
                    }
                });
                ui.add_space(2.0);
                if all_files {
                    self.all_files_list(ui, &hash, viewing.as_deref());
                } else {
                    let all_selected = file.is_none() && viewing.is_none();
                    let all_changes = RichText::new(format!("{}  {}", icon::FILES, tr("All changes")));
                    if ui.add(egui::Button::selectable(all_selected, all_changes)).clicked() {
                        self.select_commit_file(hash.clone(), None);
                    }
                    let counts = self.repos[self.active]
                        .commit_line_counts
                        .as_mut()
                        .filter(|(counted, _)| *counted == hash)
                        .and_then(|(_, task)| task.get().cloned().flatten())
                        .unwrap_or_default();
                    for (status, path) in &files {
                        let selected = file.as_deref() == Some(path.as_str());
                        let response = changed_file_row(ui, status, path, selected, counts.get(path).copied(), None);
                        if response.clicked() {
                            self.select_commit_file(hash.clone(), Some(path.clone()));
                        }
                        response.context_menu(|ui| self.commit_file_menu(ui, &hash, path, status));
                    }
                }
            });
        });
    }

    /// The stash inspector: the stash's message and reference, and the files it saved. Choosing
    /// a file shows just its changes; restoring one is offered from its menu.
    fn stash_inspector(&mut self, ui: &mut Ui) {
        let c = theme::of(ui);
        let Some(Selection::Stash { hash, file }) = self.repo().map(|r| r.selection.clone()) else { return };
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let Some(stash) = snapshot.stashes.iter().find(|s| s.hash == hash).cloned() else { return };
        // The files are listed for this stash only; a listing for another stash is not shown.
        let listing = self.repo().and_then(|r| r.stash_files.clone()).filter(|(listed, _)| *listed == hash).map(|(_, result)| result);
        let links = IssueLinks::new(&self.settings, &snapshot);

        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 12, bottom: 8 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(format!("{}  {}", icon::ARROW_LEFT, tr("Changes")))
                    .on_hover_text(tr("Back to the Changes panel (Esc)"))
                    .clicked()
                {
                    self.clear_selection();
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("inspector").auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 8, bottom: 12 }).show(ui, |ui| {
                show_subject(ui, &links, &stash.message);
                ui.add_space(10.0);
                egui::Grid::new("stash_meta").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    let caption = |ui: &mut Ui, text: &str| {
                        ui.label(RichText::new(text).small().color(c.muted));
                    };
                    caption(ui, tr("Stash"));
                    ui.label(RichText::new(stash.reference.as_str()).monospace());
                    ui.end_row();
                    caption(ui, tr("Commit"));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(short(&stash.hash)).monospace());
                        if widgets::icon_button(ui, icon::COPY, tr("Copy the full stash commit ID"), true).clicked() {
                            ui.ctx().copy_text(stash.hash.clone());
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| match &listing {
                    Some(Ok(files)) => widgets::section(ui, &tr_fmt!("Changed files ({count})", count = files.len())),
                    _ => widgets::section(ui, tr("Changed files")),
                });
                ui.add_space(2.0);
                if ui
                    .add(egui::Button::selectable(file.is_none(), RichText::new(format!("{}  {}", icon::FILES, tr("Show all changes")))))
                    .clicked()
                {
                    self.select_stash_file(stash.clone(), None);
                }
                match &listing {
                    None => widgets::loading(ui, tr("Listing files…")),
                    Some(Err(error)) => widgets::error(ui, error),
                    Some(Ok(files)) => {
                        for entry in files {
                            let selected = file.as_deref() == Some(entry.path.as_str());
                            let tag = entry.untracked.then_some(tr("untracked"));
                            let response = changed_file_row(ui, &entry.status, &entry.path, selected, None, tag);
                            if response.clicked() {
                                self.select_stash_file(stash.clone(), Some(entry.path.clone()));
                            }
                            response.context_menu(|ui| self.stash_file_menu(ui, &stash, entry));
                        }
                    }
                }
            });
        });
    }

    fn stash_file_menu(&mut self, ui: &mut Ui, stash: &Stash, file: &StashFile) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        ui.set_min_width(240.0);
        // A file the stash deletes has no version in it to restore.
        if !file.status.starts_with('D') {
            let allowed = self.idle() && snapshot.operation.is_none() && !self.has_unsaved_editor() && snapshot.is_on_branch();
            if ui
                .add_enabled(
                    allowed,
                    egui::Button::new(format!("{}  {}", icon::ARROW_COUNTER_CLOCKWISE, tr("Restore this file from the stash"))),
                )
                .clicked()
            {
                ui.close();
                self.confirm(
                    tr_fmt!("Restore {path}?", path = file.path),
                    tr_fmt!(
                        "This replaces {path} in your working files and in the staged version with its version from {reference}. Its current changes are lost; other files and the branch are not changed.",
                        path = file.path,
                        reference = stash.reference
                    ),
                    tr("Restore"),
                    crate::ui::dialogs::Pending::RestoreFromStash {
                        path: file.path.clone(),
                        stash: stash.clone(),
                        untracked: file.untracked,
                        branch: snapshot.current_branch.clone(),
                        head: snapshot.head_hash.clone(),
                    },
                );
            }
            ui.separator();
        }
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy path"))).clicked() {
            ui.close();
            ui.ctx().copy_text(file.path.clone());
        }
    }

    fn commit_file_menu(&mut self, ui: &mut Ui, hash: &str, path: &str, status: &str) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let idle = self.idle() && snapshot.operation.is_none();
        ui.set_min_width(240.0);
        if ui.button(format!("{}  {}", icon::CLOCK_COUNTER_CLOCKWISE, tr("File history"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::file_history::FileHistoryWindow::new(path.to_string())));
        }
        if !status.starts_with('D') && ui.button(format!("{}  {}", icon::USER_LIST, tr("Blame at this commit"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::blame::BlameWindow::new(path.to_string(), Some(hash.to_string()))));
        }
        // A file deleted in this commit does not exist at it, so there is no page to open.
        if !status.starts_with('D') {
            crate::git_ext::web_open_menu(
                ui,
                tr("Open file"),
                crate::git_ext::hosted_file_links(&snapshot, hash, path, self.settings.listed_hosts()),
                crate::git_ext::PUSHED_COMMIT_NOTE,
            );
        }
        // The commit's values are filled in too, though a file action's validation refuses {sha}.
        let values = crate::custom_actions::Values {
            sha: hash.to_string(),
            short_sha: short(hash).to_string(),
            file: path.to_string(),
            file_path: self.repo().map(|repo| repo.path.join(path).display().to_string()).unwrap_or_default(),
            ..self.repository_values()
        };
        self.custom_actions_submenu(ui, crate::settings::ActionScope::File, &values, self.idle());
        ui.separator();
        for (before, text) in [(false, tr("Restore this version")), (true, tr("Restore version before this commit"))] {
            if ui
                .add_enabled(idle && snapshot.is_on_branch(), egui::Button::new(format!("{}  {text}", icon::ARROW_COUNTER_CLOCKWISE)))
                .clicked()
            {
                ui.close();
                let source = if before { format!("{hash}^") } else { hash.to_string() };
                // Say whether the file comes back or goes away, before anything changes.
                let deleted = (status.starts_with('A') && before) || (status.starts_with('D') && !before);
                let what = if deleted {
                    tr_fmt!("{path} does not exist in that version, so it will be deleted.", path = path)
                } else {
                    tr_fmt!("{path} will be replaced with that version.", path = path)
                };
                self.confirm(
                    tr_fmt!("Restore {path}?", path = path),
                    tr_fmt!("{what} Staged and unstaged changes to it are lost; other files and the branch are not changed.", what = what),
                    tr("Restore"),
                    crate::ui::dialogs::Pending::RestoreFile {
                        path: path.to_string(),
                        source,
                        branch: snapshot.current_branch.clone(),
                        head: snapshot.head_hash.clone(),
                    },
                );
            }
        }
        self.lfs_menu_items(ui, path, idle);
        ui.separator();
        // A file the commit deleted has no version at it to save.
        if !status.starts_with('D') && ui.button(format!("{}  {}", icon::FLOPPY_DISK, tr("Save a copy…"))).clicked() {
            ui.close();
            self.save_commit_file_copy(hash, path);
        }
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy path"))).clicked() {
            ui.close();
            ui.ctx().copy_text(path.to_string());
        }
    }

    /// A commit's signature status, loaded once per commit and cached in egui memory.
    fn signature_for(&mut self, hash: &str, ctx: &egui::Context) -> Option<(String, egui::Color32, String)> {
        let id = egui::Id::unique(("signature", hash.to_string()));
        let repo = self.repo()?.path.clone();
        let dark = ctx.theme() == egui::Theme::Dark;
        let c = theme::colors(dark);
        let cached: Option<SignatureCell> = ctx.data(|d| d.get_temp(id));
        let cell = match cached {
            Some(cell) => cell,
            None => {
                let cell = std::sync::Arc::new(std::sync::Mutex::new(None));
                ctx.data_mut(|d| d.insert_temp(id, cell.clone()));
                let (writer, hash, ctx2) = (cell.clone(), hash.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    let status = crate::git_ext::signature_summary(&hash, &repo);
                    *writer.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
                    ctx2.request_repaint();
                });
                cell
            }
        };
        let value = cell.lock().unwrap_or_else(|p| p.into_inner()).clone();
        value.flatten().map(|summary| (summary.text, signature_color(summary.level, &c), summary.help))
    }

    /// The branches and tags that contain a commit, loaded once per commit and cached in egui
    /// memory. The cache also keys on the snapshot's branches and tags, so a moved branch or a new
    /// tag loads again while an unrelated repaint does not run Git.
    fn containing_for(&self, hash: &str, snapshot: &Snapshot, ctx: &egui::Context) -> Option<Option<ContainingRefs>> {
        let id = egui::Id::unique(("containing", hash.to_string()));
        let repo = self.repo()?.path.clone();
        let key = refs_fingerprint(snapshot);
        let cached: Option<(u64, ContainingCell)> = ctx.data(|d| d.get_temp(id));
        let cell = match cached {
            Some((cached_key, cell)) if cached_key == key => cell,
            _ => {
                let cell: ContainingCell = std::sync::Arc::new(std::sync::Mutex::new(None));
                ctx.data_mut(|d| d.insert_temp(id, (key, cell.clone())));
                let (writer, hash, ctx2) = (cell.clone(), hash.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    // A failure is recorded too, so the rows are left out rather than loading forever.
                    let refs = GitClient::new().containing_refs(&hash, &repo).ok();
                    *writer.lock().unwrap_or_else(|p| p.into_inner()) = Some(refs);
                    ctx2.request_repaint();
                });
                cell
            }
        };
        let value = cell.lock().unwrap_or_else(|p| p.into_inner()).clone();
        value
    }
}

/// A fingerprint of the refs that decide a commit's containing list: each branch's name, tip and
/// kind, and each tag's name and tip.
fn refs_fingerprint(snapshot: &Snapshot) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for branch in &snapshot.branches {
        (&branch.name, &branch.tip, branch.is_remote).hash(&mut hasher);
    }
    snapshot.tags.hash(&mut hasher);
    snapshot.tag_tips.hash(&mut hasher);
    hasher.finish()
}

/// The Branches and First tag rows of the commit inspector. Branches lists the local branches
/// (current first) and then the remote-tracking ones, with the full list on hover. While the refs
/// load, Branches shows a placeholder; when Git could not say, both rows are left out.
fn containing_rows(ui: &mut Ui, c: &theme::Colors, containing: &Option<Option<ContainingRefs>>) {
    let caption = |ui: &mut Ui, text: &str| {
        ui.label(RichText::new(text).small().color(c.muted));
    };
    match containing {
        None => {
            caption(ui, tr("Branches"));
            ui.label(RichText::new("…").color(c.muted));
            ui.end_row();
        }
        Some(None) => {}
        Some(Some(refs)) => {
            let names: Vec<&str> = refs.local.iter().chain(&refs.remote).map(String::as_str).collect();
            caption(ui, tr("Branches"));
            if names.is_empty() {
                ui.label(RichText::new(tr("Not on any branch")).color(c.muted));
            } else {
                // Long lists are cut short to keep the inspector tidy; the hover text has them all.
                let shown = names.len().min(8);
                let mut text = names[..shown].join(", ");
                if names.len() > shown {
                    text = tr_fmt!("{names} and {count} more", names = text, count = names.len() - shown);
                }
                ui.add(egui::Label::new(text).wrap()).on_hover_text(names.join("\n"));
            }
            ui.end_row();
            if let Some(tag) = &refs.first_tag {
                caption(ui, tr("First tag"));
                ui.horizontal_wrapped(|ui| {
                    ui.label(tag);
                    if refs.tag_count > 1 {
                        ui.label(RichText::new(tr_fmt!("and {count} later", count = refs.tag_count - 1)).color(c.muted));
                    }
                });
                ui.end_row();
            }
        }
    }
}

/// One changed file in an inspector's list: its change letter, then its path, with an optional
/// tag and line counts laid out from the right. A long path is shortened, not the counts.
fn changed_file_row(ui: &mut Ui, status: &str, path: &str, selected: bool, count: Option<LineCount>, tag: Option<&str>) -> egui::Response {
    let c = theme::of(ui);
    let color = widgets::change_letter_color(ui, status);
    ui.horizontal(|ui| {
        ui.label(RichText::new(status.chars().next().unwrap_or('M').to_string()).monospace().strong().color(color));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(count) = count {
                crate::ui::changes::line_count(ui, count);
            }
            if let Some(tag) = tag {
                ui.label(RichText::new(tag).small().color(c.muted));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Button::selectable(selected, path).truncate())
            })
            .inner
        })
        .inner
    })
    .inner
    .on_hover_text(path)
}

/// The colour for a signature's level, as the Mac app colours it: green when verified, orange
/// for an untrusted key, red when bad, and secondary when it cannot be checked.
fn signature_color(level: u8, c: &theme::Colors) -> egui::Color32 {
    match level {
        0 => c.added,
        1 => c.warning,
        2 => c.danger,
        _ => c.muted,
    }
}

/// The lines of a commit's description shown before it scrolls.
const DESCRIPTION_LINES: f32 = 8.0;

/// A commit or stash message's subject line, with its issue links. Text without links is drawn as a
/// single label, as it always was.
fn show_subject(ui: &mut Ui, links: &IssueLinks, subject: &str) {
    let segments = links.segments(subject);
    if segments.iter().any(|segment| segment.url.is_some()) {
        show_linked(ui, &segments, |text| RichText::new(text).size(16.0).strong());
    } else {
        ui.label(RichText::new(subject).size(16.0).strong());
    }
}

/// Shows text in segments, with each link underlined in the accent colour. Clicking a link opens its
/// address in the browser, and hovering shows the address. `plain` styles the text of every segment.
/// Each line of the text wraps on its own, as a label's own line breaks do.
fn show_linked(ui: &mut Ui, segments: &[Segment], plain: impl Fn(&str) -> RichText) {
    let accent = theme::of(ui).accent;
    let mut lines: Vec<Vec<(&str, Option<&str>)>> = vec![Vec::new()];
    for segment in segments {
        for (index, part) in segment.text.split('\n').enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty() {
                lines.last_mut().expect("at least one line").push((part, segment.url.as_deref()));
            }
        }
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for line in lines {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if line.is_empty() {
                    ui.label(plain(" "));
                }
                for (text, url) in line {
                    match url {
                        Some(url) => {
                            let label = egui::Label::new(plain(text).color(accent).underline()).sense(egui::Sense::click());
                            let response = ui.add(label).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(url);
                            if response.clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        }
                        None => {
                            ui.label(plain(text));
                        }
                    }
                }
            });
        }
    });
}

/// A commit's description. One of up to about eight lines is shown whole; a longer one is held to
/// that height, never more than 40% of the panel and never less than three lines, in a tinted box
/// that scrolls on its own. Each commit's box starts at the top.
pub(crate) fn commit_description(ui: &mut egui::Ui, body: &str, hash: &str, panel_height: f32, links: &IssueLinks) {
    let color = ui.visuals().text_color().gamma_multiply(0.85);
    let text = RichText::new(body).color(color);
    let segments = links.segments(body);
    // The same text, with its links when it has any; the box's height is measured from the plain text.
    let show = |ui: &mut egui::Ui| {
        if segments.iter().any(|segment| segment.url.is_some()) {
            show_linked(ui, &segments, |text| RichText::new(text).color(color));
        } else {
            ui.label(text.clone());
        }
    };
    let font = egui::TextStyle::Body.resolve(ui.style());
    let line = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let galley = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        ui.available_width() - 20.0,
        egui::TextStyle::Body,
    );
    let limit = (line * DESCRIPTION_LINES).min(panel_height * 0.4).max(line * 3.0);
    if galley.size().y <= limit + 1.0 {
        show(ui);
        return;
    }
    let c = crate::theme::of(ui);
    egui::Frame::new().fill(c.subtle_bg).corner_radius(6.0).inner_margin(egui::Margin { left: 8, right: 4, top: 6, bottom: 6 }).show(
        ui,
        |ui| {
            // A solid bar rather than egui's floating one, which fades out until hovered.
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            egui::ScrollArea::vertical()
                .id_salt(("commit-description", hash))
                .max_height(limit)
                .auto_shrink([false, true])
                // Always drawn, so the box reads as one that scrolls.
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    show(ui);
                });
        },
    );
}

#[cfg(test)]
mod tests {

    use super::signature_color;
    use crate::theme;

    #[test]
    fn signature_levels_take_the_mac_apps_colours() {
        for dark in [false, true] {
            let c = theme::colors(dark);
            assert_eq!(signature_color(0, &c), c.added, "verified is green");
            assert_eq!(signature_color(1, &c), c.warning, "untrusted is orange");
            assert_eq!(signature_color(2, &c), c.danger, "bad is red");
            assert_eq!(signature_color(3, &c), c.muted, "cannot be checked is secondary");
        }
    }
}
