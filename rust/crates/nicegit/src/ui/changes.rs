use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Color32, RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::line_counts::LineCount;
use nicegit_core::{Snapshot, StatusEntry, StatusKind};

use crate::app::{NiceGitApp, Repo, Selection};
use crate::i18n::{fill, tr, tr_count, tr_fmt};
use crate::settings::FileView;
use crate::theme;
use crate::tools::{self, widgets};
use crate::ui::dialogs::Pending;

/// A changed file's status, in the interface's language.
pub fn kind_title(kind: StatusKind) -> &'static str {
    match kind {
        StatusKind::Added => tr("Added"),
        StatusKind::Modified => tr("Modified"),
        StatusKind::Deleted => tr("Deleted"),
        StatusKind::Renamed => tr("Renamed"),
        StatusKind::Conflicted => tr("Conflict"),
        StatusKind::Untracked => tr("Untracked"),
    }
}

/// The icon and colour for a changed file.
pub fn kind_icon(ui: &Ui, kind: StatusKind) -> (&'static str, Color32) {
    let c = theme::of(ui);
    match kind {
        StatusKind::Added => (icon::PLUS, c.added),
        StatusKind::Untracked => (icon::PLUS, c.added),
        StatusKind::Deleted => (icon::MINUS, c.removed),
        StatusKind::Renamed => (icon::ARROW_RIGHT, c.renamed),
        StatusKind::Conflicted => (icon::WARNING, c.conflict),
        StatusKind::Modified => (icon::PENCIL_SIMPLE, c.warning),
    }
}

/// An outlined button in a semantic colour, as used for "Stage All Changes".
fn outlined(ui: &mut Ui, text: &str, color: Color32, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).small().strong().color(color))
            .fill(Color32::TRANSPARENT)
            .stroke(egui::Stroke::new(1.0, color)),
    )
}

/// A directory in the tree view: files directly inside it and its subdirectories.
#[derive(Default)]
struct Folder {
    files: Vec<StatusEntry>,
    folders: BTreeMap<String, Folder>,
}

impl Folder {
    /// Groups entries by path. A deleted file and an untracked folder can share a prefix,
    /// so files and folders are kept apart rather than merged by name.
    fn build(entries: &[StatusEntry]) -> Folder {
        let mut root = Folder::default();
        for entry in entries {
            let trimmed = entry.path.trim_end_matches('/');
            let mut parts: Vec<&str> = trimmed.split('/').collect();
            parts.pop();
            let mut folder = &mut root;
            for part in parts {
                folder = folder.folders.entry(part.to_string()).or_default();
            }
            folder.files.push(entry.clone());
        }
        root
    }

    fn count(&self) -> usize {
        self.files.len() + self.folders.values().map(Folder::count).sum::<usize>()
    }

    /// Every file under this folder, in its subfolders too.
    fn entries(&self) -> Vec<StatusEntry> {
        let mut entries = self.files.clone();
        for folder in self.folders.values() {
            entries.extend(folder.entries());
        }
        entries
    }
}

/// The Changes panel's file lists for one snapshot, narrowed by one filter and shown in one view:
/// both sections sorted, the filtered matches of each, and their folder trees in the Tree view.
/// Kept on the repository and rebuilt only when the snapshot, the filter, or the view changes.
pub(crate) struct ChangeLists {
    /// The snapshot the lists were built from. Held so its identity can be compared by pointer.
    snapshot: Arc<Snapshot>,
    filter: String,
    tree: bool,
    all_unstaged: Vec<StatusEntry>,
    all_staged: Vec<StatusEntry>,
    unstaged: Vec<StatusEntry>,
    staged: Vec<StatusEntry>,
    unstaged_tree: Folder,
    staged_tree: Folder,
}

impl ChangeLists {
    fn new(snapshot: Arc<Snapshot>, filter: &str, tree: bool) -> Self {
        let all_unstaged = sorted(snapshot.status.iter().filter(|e| e.is_unstaged()).cloned().collect());
        let all_staged = sorted(snapshot.status.iter().filter(|e| e.is_staged()).cloned().collect());
        let unstaged: Vec<StatusEntry> = all_unstaged.iter().filter(|e| matches_filter(e, filter)).cloned().collect();
        let staged: Vec<StatusEntry> = all_staged.iter().filter(|e| matches_filter(e, filter)).cloned().collect();
        // Folders are only built for the Tree view, which is the only one that draws them.
        let (unstaged_tree, staged_tree) =
            if tree { (Folder::build(&unstaged), Folder::build(&staged)) } else { (Folder::default(), Folder::default()) };
        Self { snapshot, filter: filter.to_string(), tree, all_unstaged, all_staged, unstaged, staged, unstaged_tree, staged_tree }
    }
}

impl NiceGitApp {
    /// The Changes panel's lists for `snapshot`, filter, and view: the cached ones when those have
    /// not changed since they were built, otherwise rebuilt and cached.
    fn change_lists(&mut self, snapshot: &Arc<Snapshot>, filter: &str, tree: bool) -> Arc<ChangeLists> {
        let repo = &mut self.repos[self.active];
        if let Some(lists) = &repo.change_lists {
            if Arc::ptr_eq(&lists.snapshot, snapshot) && lists.filter == filter && lists.tree == tree {
                return lists.clone();
            }
        }
        let lists = Arc::new(ChangeLists::new(snapshot.clone(), filter, tree));
        repo.change_lists = Some(lists.clone());
        lists
    }

    pub fn changes_panel(&mut self, ui: &mut Ui) {
        // Shares the snapshot rather than copying it, so drawing leaves the repository free to change.
        let Some(snapshot) = self.repo().and_then(|r| r.snapshot.clone()) else { return };
        let c = theme::of(ui);
        let idle = self.idle();
        // A long list of changes can be narrowed by path. The field shows once there are many, and
        // stays while the filter holds text or the field has focus, so it never hides itself.
        let filter = self.repo().map(|r| r.change_filter.clone()).unwrap_or_default();
        let filtering = !filter.trim().is_empty();
        let tree = self.settings.file_view == FileView::Tree;
        let lists = self.change_lists(&snapshot, &filter, tree);
        let (all_unstaged, all_staged) = (&lists.all_unstaged, &lists.all_staged);
        let (unstaged, staged) = (&lists.unstaged, &lists.staged);
        let focus_requested = filter_focus_requested(ui.ctx());
        let show_filter = snapshot.status.len() > FILTER_FROM || filtering || filter_had_focus(ui.ctx()) || focus_requested;
        let shown = |part: &[StatusEntry], whole: &[StatusEntry]| {
            if filtering {
                tr_fmt!("{shown} of {total}", shown = part.len(), total = whole.len())
            } else {
                whole.len().to_string()
            }
        };

        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 14, bottom: 6 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                let count = snapshot.status.len();
                ui.label(RichText::new(tr_count("{count} file change on", "{count} file changes on", count)).strong());
                widgets::pill(ui, &snapshot.current_branch, c.local_branch);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("File view")).color(c.muted));
                ui.selectable_value(&mut self.settings.file_view, FileView::Path, tr("Path"));
                ui.selectable_value(&mut self.settings.file_view, FileView::Tree, tr("Tree"));
            });
            let mut filter_focused = false;
            if show_filter {
                ui.add_space(6.0);
                let field = widgets::search_field(ui, &mut self.repos[self.active].change_filter, tr("Filter changed files"));
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter changed files")));
                if focus_requested {
                    field.request_focus();
                }
                filter_focused = field.has_focus() || focus_requested;
            }
            // Stamped with the pass it was drawn in, so a panel no longer drawn leaves no stale focus.
            let pass = ui.ctx().cumulative_pass_nr();
            ui.ctx().data_mut(|data| data.insert_temp(filter_focus_key(), (pass, filter_focused)));
        });
        ui.separator();

        let commit = egui::Panel::bottom("commit_box")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 14, top: 10, bottom: 14 }))
            .show(ui, |ui| self.commit_box(ui, &snapshot, all_staged.len()));
        self.tour_targets.commit_box = Some(commit.response.rect);

        if let Some(undo) = self.repo().and_then(|r| r.discard_undo.last().cloned()) {
            let more = self.repo().map(|r| r.discard_undo.len().saturating_sub(1)).unwrap_or(0);
            egui::Frame::new().fill(c.subtle_bg).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let more = if more > 0 { format!(" {}", tr_fmt!("(and {count} earlier)", count = more)) } else { String::new() };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{}  {}",
                                icon::TRASH,
                                tr_fmt!("Discarded changes to {path}{more}", path = undo.path, more = more)
                            ))
                            .color(c.muted),
                        )
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, icon::X, tr("Dismiss"), true).clicked() {
                            self.repos[self.active].discard_undo.clear();
                        }
                        if ui
                            .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::ARROW_COUNTER_CLOCKWISE, tr("Undo discard"))))
                            .clicked()
                        {
                            self.undo_discard();
                        }
                    });
                });
            });
        }
        if snapshot.status.is_empty() && !show_filter && snapshot.operation.is_none() && self.onboarding.is_none() {
            ui.vertical_centered(|ui| {
                let room = ui.available_height();
                ui.add_space(((room - 154.) * 0.38).max(0.));
                if room > 155. {
                    self.sprig_picture(ui, crate::ui::onboarding::Pose::Cheer, 68.);
                }
                ui.label(RichText::new(tr("All clean")).size(16.).strong());
                ui.label(RichText::new(tr("Nothing to commit. Files you change show up here.")).color(c.muted));
                if let Some(upstream) = &snapshot.upstream {
                    if let (Some(ahead), Some(behind)) = (snapshot.ahead, snapshot.behind) {
                        ui.add(egui::Label::new(format!("{upstream}  ↑ {ahead}  ↓ {behind}")).truncate());
                        if ahead > 0 && behind == 0 && snapshot.is_on_branch() && widgets::primary_button(ui, tr("Push"), idle).clicked() {
                            self.push();
                        }
                    }
                } else if snapshot.is_on_branch()
                    && snapshot.head_hash.is_some()
                    && !snapshot.remotes.is_empty()
                    && widgets::primary_button(ui, tr("Publish"), idle).clicked()
                {
                    self.push();
                }
            });
            return;
        }
        // The two sections share the room equally, each listing its files in a scroll area of its
        // own, so a long unstaged list never pushes the staged files out of sight. A narrow panel drops "files" from the titles so their
        // counts stay visible; if even that does not fit, the title is truncated rather than running
        // under the buttons. The accessible label keeps the full wording.
        let compact = ui.available_width() - 20.0 < 380.0;
        let (unstaged_title, staged_title) =
            if compact { (tr("Unstaged"), tr("Staged")) } else { (tr("Unstaged files"), tr("Staged files")) };
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        // The height of the staged header and the gap above it, measured last frame, so the room
        // can be shared out before they are drawn.
        let gap_id = egui::Id::unique("changes-staged-gap");
        let last_gap = ui.data(|d| d.get_temp::<f32>(gap_id)).unwrap_or(0.0);
        let section = egui::Margin { left: 10, right: 10, top: 6, bottom: 4 };
        let header = egui::Frame::new().inner_margin(section).show(ui, |ui| {
            egui::containers::Sides::new().shrink_left().truncate().show(
                ui,
                |ui| {
                    let count = shown(unstaged, all_unstaged);
                    let full = tr_fmt!("Unstaged files ({count})", count = count);
                    ui.label(RichText::new(format!("{}  {}", icon::CARET_DOWN, tr_fmt!("{title} ({count})", title = unstaged_title, count = count))).strong())
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
                },
                |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // The bulk buttons act on every file in their section, not only the shown ones.
                        let enabled = idle && !all_unstaged.is_empty();
                        let stage_all = outlined(ui, if compact { tr("Stage All") } else { tr("Stage All Changes") }, c.accent, enabled);
                        stage_all.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tr("Stage All Changes")));
                        let stage_all = if filtering {
                            stage_all.on_hover_text(tr_fmt!(
                                "Stages all {count} unstaged files, including those hidden by the filter",
                                count = all_unstaged.len()
                            ))
                        } else {
                            stage_all
                        };
                        if stage_all.clicked() {
                            self.act_index("Stage all", |client, path| client.stage_all(path).map(|_| None));
                        }
                        // Keeps the discard icon clear of the Stage All button.
                        ui.add_space(8.0);
                        // Counted every frame, but only collected when the button is clicked.
                        let discardable = all_unstaged.iter().filter(|e| e.kind != StatusKind::Conflicted).count();
                        let discard_all_enabled = idle && discardable > 0;
                        let discard_tip = if filtering {
                            tr_fmt!("Discards changes to all {count} unstaged files, including those hidden by the filter", count = discardable)
                        } else {
                            tr("Discard all changes…").to_string()
                        };
                        let discard_all = widgets::icon_button(ui, icon::TRASH, &discard_tip, discard_all_enabled);
                        discard_all.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, discard_all_enabled, tr("Discard all changes…")));
                        if discard_all.clicked() {
                            let entries: Vec<StatusEntry> =
                                all_unstaged.iter().filter(|e| e.kind != StatusKind::Conflicted).cloned().collect();
                            let hidden = if filtering { format!(" {}", tr("Files hidden by the filter are included.")) } else { String::new() };
                            self.confirm(
                                tr("Discard all changes?"),
                                tr_fmt!(
                                    "Staged and unstaged changes to {count} file(s) are lost, and untracked files are deleted. This cannot be undone.{hidden}",
                                    count = entries.len(),
                                    hidden = hidden
                                ),
                                tr("Discard all"),
                                Pending::DiscardAll(entries),
                            );
                        }
                        // Saves every unstaged change, untracked files included, for the person to keep or share.
                        let save_tip = if filtering {
                            tr("Save unstaged changes as a patch, including untracked files and those hidden by the filter")
                        } else {
                            tr("Save unstaged changes as a patch, including untracked files")
                        };
                        if widgets::icon_button(ui, icon::FLOPPY_DISK, save_tip, idle && !all_unstaged.is_empty()).clicked() {
                            let name = self.section_patch_name(false);
                            self.save_working_patch(false, None, true, &name);
                        }
                    });
                },
            );
        })
        .response
        .rect
        .height();
        // The room left for both lists, after the staged header and the gap above it; egui also
        // leaves a line of item spacing after the unstaged list.
        let gap = if last_gap > 0.0 { last_gap } else { header + 24.0 };
        let room = (ui.available_height() - gap - ui.spacing().item_spacing.y).max(row * 4.0);
        // A short unstaged list is as tall as its files, so a few changes do not leave half the
        // panel empty above the staged list; a longer one gets half, and the staged files keep
        // the other half however few they are. The tree's folder rows are not counted ahead, and
        // with nothing changed Sprig needs space, so those keep the even split.
        let unstaged_height = if tree || (unstaged.is_empty() && all_staged.is_empty()) {
            room / 2.0
        } else {
            (unstaged.len().max(1) as f32 * ROW_HEIGHT + 12.0).max(row * 3.0).min(room / 2.0)
        };
        list_area(ui, "changes-unstaged", unstaged_height, |ui| {
            if unstaged.is_empty() && !all_unstaged.is_empty() {
                ui.label(RichText::new(format!("   {}", tr("No matching files"))).small().color(c.muted));
            } else if unstaged.is_empty() && all_staged.is_empty() {
                // Nothing to commit at all: Sprig cheers, and says where changes will appear.
                ui.vertical_centered(|ui| {
                    ui.add_space(((ui.available_height() - 150.0) / 2.0).max(6.0));
                    self.sprig_picture(ui, crate::ui::onboarding::Pose::Cheer, 72.0);
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("All clean")).size(15.0).strong());
                    ui.label(RichText::new(tr("Nothing to commit. Files you change show up here.")).small().color(c.muted));
                });
            } else if unstaged.is_empty() {
                ui.label(RichText::new(format!("   {}", tr("No unstaged changes"))).small().color(c.muted));
            } else if tree {
                self.folder_rows(ui, &lists.unstaged_tree, "", false, idle, &snapshot, 0);
            } else {
                for entry in unstaged {
                    self.change_row(ui, entry, false, idle, &snapshot, &entry.path);
                }
            }
        });
        let gap_top = ui.cursor().top();
        ui.add_space(8.0);
        ui.separator();
        // Absorbing needs a branch, no unfinished operation, and no unsaved editor text.
        let absorb_ready =
            idle && !all_staged.is_empty() && snapshot.is_on_branch() && snapshot.operation.is_none() && !self.has_unsaved_editor();
        egui::Frame::new().inner_margin(section).show(ui, |ui| {
            egui::containers::Sides::new().shrink_left().truncate().show(
                ui,
                |ui| {
                    let count = shown(staged, all_staged);
                    let full = tr_fmt!("Staged files ({count})", count = count);
                    ui.label(
                        RichText::new(format!(
                            "{}  {}",
                            icon::CARET_DOWN,
                            tr_fmt!("{title} ({count})", title = staged_title, count = count)
                        ))
                        .strong(),
                    )
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &full));
                },
                |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let enabled = idle && !all_staged.is_empty();
                        let unstage_all =
                            outlined(ui, if compact { tr("Unstage All") } else { tr("Unstage All Changes") }, c.accent, enabled);
                        unstage_all.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tr("Unstage All Changes")));
                        let unstage_all = if filtering {
                            unstage_all.on_hover_text(tr_fmt!(
                                "Unstages all {count} staged files, including those hidden by the filter",
                                count = all_staged.len()
                            ))
                        } else {
                            unstage_all
                        };
                        if unstage_all.clicked() {
                            self.act_index("Unstage all", |client, path| client.unstage_all(path).map(|_| None));
                        }
                        let save_tip = if filtering {
                            tr("Save staged changes as a patch, including files hidden by the filter")
                        } else {
                            tr("Save staged changes as a patch")
                        };
                        if widgets::icon_button(ui, icon::FLOPPY_DISK, save_tip, idle && !all_staged.is_empty()).clicked() {
                            let name = self.section_patch_name(true);
                            self.save_working_patch(true, None, false, &name);
                        }
                        let absorb_tip = tr("Absorb staged changes into the earlier commits that last changed their lines");
                        if widgets::icon_button(ui, icon::GIT_MERGE, absorb_tip, absorb_ready).clicked() {
                            self.open_tool(Box::new(tools::absorb::AbsorbWindow::new(&snapshot)));
                        }
                    });
                },
            );
        });
        let gap = ui.cursor().top() - gap_top;
        // The staged list takes the rest, so it reaches down to the commit box.
        let staged_height = ui.available_height().max(row);
        list_area(ui, "changes-staged", staged_height, |ui| {
            if staged.is_empty() && !all_staged.is_empty() {
                ui.label(RichText::new(format!("   {}", tr("No matching files"))).small().color(c.muted));
            } else if staged.is_empty() {
                ui.label(RichText::new(format!("   {}", tr("Stage files to include them in the next commit"))).small().color(c.muted));
            } else if tree {
                self.folder_rows(ui, &lists.staged_tree, "", true, idle, &snapshot, 0);
            } else {
                for entry in staged {
                    self.change_row(ui, entry, true, idle, &snapshot, &entry.path);
                }
            }
        });
        if (gap - last_gap).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(gap_id, gap));
            ui.ctx().request_repaint();
        }
    }

    /// `prefix` is the repository-relative path of `folder`, empty at the top of the tree.
    #[allow(clippy::too_many_arguments)]
    fn folder_rows(&mut self, ui: &mut Ui, folder: &Folder, prefix: &str, staged: bool, idle: bool, snapshot: &Snapshot, depth: usize) {
        let c = theme::of(ui);
        let filtering = self.repo().is_some_and(|r| !r.change_filter.trim().is_empty());
        for (name, child) in &folder.folders {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            // While filtering, folders open so their matches show. That uses its own open state, so
            // the folder's saved state is left as the user set it.
            let id = ui.make_persistent_id(("folder", staged, depth, name, filtering));
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
            if filtering {
                state.set_open(true);
            }
            state
                .show_header(ui, |ui| {
                    let row = ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}  {name}", icon::FOLDER)).color(c.muted));
                        ui.label(RichText::new(child.count().to_string()).small().color(c.muted));
                    });
                    // The whole row opens the menu, not only the arrow that opens the folder.
                    let response = ui.interact(row.response.rect, id.with("menu"), egui::Sense::click());
                    let files = child.count();
                    let files_text = tr_count("{count} file", "{count} files", files);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            true,
                            tr_fmt!("Folder {name}, {files}", name = name, files = files_text),
                        )
                    });
                    response.context_menu(|ui| self.folder_menu(ui, child, &path, staged, idle));
                })
                .body(|ui| self.folder_rows(ui, child, &path, staged, idle, snapshot, depth + 1));
        }
        for entry in &folder.files {
            self.change_row(ui, entry, staged, idle, snapshot, entry.file_name());
        }
    }

    /// The menu on a folder header. It acts on the files this list shows under the folder, in its
    /// subfolders too, so a filter limits it to the matches.
    fn folder_menu(&mut self, ui: &mut Ui, folder: &Folder, path: &str, staged: bool, idle: bool) {
        ui.set_min_width(230.0);
        let entries = folder.entries();
        let filtering = self.repo().is_some_and(|r| !r.change_filter.trim().is_empty());
        let scope = if filtering { format!(" {}", tr("Only files shown by the filter are included.")) } else { String::new() };
        if staged {
            let count = entries.len();
            let files = tr_count("{count} file", "{count} files", count);
            if ui.add_enabled(idle && count > 0, egui::Button::new(format!("{}  {}", icon::MINUS_CIRCLE, tr("Unstage folder")))).clicked() {
                ui.close();
                let folder_path = path.to_string();
                self.act_index("Unstage folder", move |client, repo| {
                    for entry in &entries {
                        client.unstage(entry, repo)?;
                    }
                    Ok(Some(tr_fmt!("Unstaged {files} in {folder}.", files = files, folder = folder_path)))
                });
            }
        } else {
            // Conflicted files are left out, as their row leaves out Stage: staging one would mark
            // its conflicts resolved.
            let stageable: Vec<String> = entries.iter().filter(|e| e.kind != StatusKind::Conflicted).map(|e| e.path.clone()).collect();
            let count = stageable.len();
            let files = tr_count("{count} file", "{count} files", count);
            if ui.add_enabled(idle && count > 0, egui::Button::new(format!("{}  {}", icon::PLUS_CIRCLE, tr("Stage folder")))).clicked() {
                ui.close();
                let folder_path = path.to_string();
                self.act_index("Stage folder", move |client, repo| {
                    client
                        .stage_paths(&stageable, repo)
                        .map(|_| Some(tr_fmt!("Staged {files} in {folder}.", files = files, folder = folder_path)))
                });
            }
            let discardable: Vec<StatusEntry> = entries.into_iter().filter(|e| e.kind != StatusKind::Conflicted).collect();
            if ui
                .add_enabled(
                    idle && !discardable.is_empty(),
                    egui::Button::new(format!("{}  {}", icon::TRASH, tr("Discard folder changes…"))),
                )
                .clicked()
            {
                ui.close();
                let text = tr_fmt!(
                    "Staged and unstaged changes to {count} file(s) are lost, and untracked files are deleted. This cannot be undone.{scope}",
                    count = discardable.len(),
                    scope = scope
                );
                self.confirm(tr_fmt!("Discard changes in {path}?", path = path), text, tr("Discard"), Pending::DiscardAll(discardable));
            }
        }
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy folder path"))).clicked() {
            ui.close();
            ui.ctx().copy_text(format!("{path}/"));
        }
    }

    fn change_row(&mut self, ui: &mut Ui, entry: &StatusEntry, staged: bool, idle: bool, snapshot: &Snapshot, label: &str) {
        // A row scrolled out of view keeps its room but draws nothing. The test is the clip rect, not
        // visibility: egui reports a pass it is about to discard as invisible throughout.
        let width = ui.available_width();
        let row = egui::Rect::from_min_size(ui.next_widget_position(), egui::vec2(width, ROW_HEIGHT));
        if !row.intersects(ui.clip_rect()) {
            // Still described to screen readers and tests, as the history rows are, so the file stays
            // findable while it is out of view.
            let (_, response) = ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), egui::Sense::hover());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, row_text(entry, label)));
            return;
        }
        let _c = theme::of(ui);
        let selected =
            matches!(self.repo().map(|r| &r.selection), Some(Selection::Change { entry: e, staged: s }) if e == entry && *s == staged);
        let height = ROW_HEIGHT;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        // "src/app.rs, modified, staged": the row is the file, and its buttons are named apart.
        response.widget_info(|| {
            let place = if staged { tr("staged") } else { tr("unstaged") };
            egui::WidgetInfo::labeled(
                egui::Role::ListItem,
                true,
                tr_fmt!("{name}, {kind}, {place}", name = row_text(entry, label), kind = kind_title(entry.kind), place = place),
            )
        });
        widgets::mark_selected(ui.ctx(), response.id, selected);
        if selected {
            ui.painter().rect_filled(rect, 6.0, ui.visuals().selection.bg_fill);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let mut child = ui.new_child(
            egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let (glyph, color) = kind_icon(&child, entry.kind);
        // The glyph is a private-use character, so it is named by the status it shows.
        child
            .label(RichText::new(glyph).color(color))
            .on_hover_text(kind_title(entry.kind))
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, kind_title(entry.kind)));
        let mut text = row_text(entry, label);
        if entry.is_staged() && entry.is_unstaged() && entry.kind != StatusKind::Conflicted {
            text.push_str(" · ");
            text.push_str(tr("Partly staged"));
        }
        let mut stage_clicked = false;
        let mut discard_clicked = false;
        let mut resolve_clicked = false;
        let counts = self.repos[self.active].line_counts.as_mut().and_then(|task| task.get()).and_then(|counts| counts.as_ref());
        let count =
            counts.and_then(|counts| if staged { counts.staged.get(&entry.path) } else { counts.unstaged.get(&entry.path) }).copied();
        let large = counts.and_then(|counts| counts.large.get(&entry.path)).copied();
        let teach = !staged
            && (self.onboarding.is_some()
                || (!self.settings.hide_guidance && child.available_width() >= 340.0 && snapshot.status.len() == 1));
        let buttons = if staged {
            1.0
        } else if teach {
            3.5
        } else {
            2.0
        };
        let reused = entry.kind == StatusKind::Conflicted && snapshot.reused_resolutions.contains(&entry.path);
        let counts_width =
            if count.is_some() { 64.0 } else { 0.0 } + if large.is_some() { 64.0 } else { 0.0 } + if reused { 130.0 } else { 0.0 };
        let label_width = (child.available_width() - buttons * 30.0 - counts_width).max(40.0);
        child.allocate_ui_with_layout(egui::vec2(label_width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(text).color(ui.visuals().text_color())).truncate().selectable(false))
                .on_hover_text(&entry.path);
        });
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if staged {
                stage_clicked = widgets::icon_button(ui, icon::MINUS_CIRCLE, tr("Unstage"), idle).clicked();
            } else {
                discard_clicked =
                    widgets::icon_button(ui, icon::TRASH, tr("Discard changes…"), idle && entry.kind != StatusKind::Conflicted).clicked();
                if entry.kind == StatusKind::Conflicted {
                    resolve_clicked = widgets::icon_button(ui, icon::GIT_DIFF, tr("Resolve conflict…"), true).clicked();
                    if reused {
                        let c = theme::of(ui);
                        ui.label(RichText::new(tr("Resolved from memory")).small().color(c.muted))
                            .on_hover_text(tr("Git reused a resolution you recorded earlier. Check it, then mark the file resolved."));
                    }
                } else {
                    let control = if teach {
                        outlined(ui, tr("Stage"), theme::of(ui).accent, idle)
                    } else {
                        widgets::icon_button(ui, icon::PLUS_CIRCLE, tr("Stage"), idle)
                    };
                    if self.onboarding.is_some() {
                        // Keep the filename and the Stage target visible together, leaving Discard outside.
                        self.tour_targets.changes =
                            Some(egui::Rect::from_min_max(rect.min, egui::pos2(control.rect.right() + 4., rect.bottom())));
                    }
                    stage_clicked = control.clicked();
                }
            }
            if let Some(count) = count {
                line_count(ui, count);
            }
            // A file this large is easy to commit by mistake and hard to remove from history.
            if let Some(bytes) = large {
                let c = theme::of(ui);
                ui.label(RichText::new(format!("{} {}", icon::WARNING, megabytes(bytes))).small().color(c.warning)).on_hover_text(tr(
                    "A large file. GitHub warns about files over 50 MB and refuses files over 100 MB; consider Git LFS or ignoring it.",
                ));
            }
        });
        if resolve_clicked {
            self.open_tool(Box::new(tools::conflict::ConflictWindow::new(entry.path.clone())));
        }
        if stage_clicked {
            let entry = entry.clone();
            if staged {
                self.act_index("Unstage", move |client, path| client.unstage(&entry, path).map(|_| None));
            } else {
                self.act_index("Stage", move |client, path| client.stage(&entry.path, path).map(|_| None));
            }
        } else if discard_clicked {
            self.confirm_discard(entry.clone());
        } else if response.clicked() {
            self.select_change(entry.clone(), staged);
        } else if response.double_clicked() && entry.kind == StatusKind::Conflicted {
            self.open_tool(Box::new(tools::conflict::ConflictWindow::new(entry.path.clone())));
        }
        response.context_menu(|ui| self.change_menu(ui, entry, staged, idle, snapshot));
    }

    /// Lock and unlock items for a file that Git LFS stores. Shown only for such files.
    pub(crate) fn lfs_menu_items(&mut self, ui: &mut Ui, path: &str, idle: bool) {
        if !self.uses_lfs(ui.ctx(), path) {
            return;
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::LOCK_SIMPLE, tr("Lock file (LFS)")))).clicked() {
            ui.close();
            let path = path.to_string();
            self.act("Lock file", move |client, repo| {
                client.lock(&path, repo).map(|_| Some(tr_fmt!("Locked {path} with Git LFS.", path = path)))
            });
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::LOCK_SIMPLE_OPEN, tr("Unlock file (LFS)")))).clicked() {
            ui.close();
            let path = path.to_string();
            self.act("Unlock file", move |client, repo| {
                let target = nicegit_core::lfs::LockTarget::Path(path.clone());
                client.unlock(&target, false, repo).map(|()| Some(tr_fmt!("Unlocked {path}.", path = path)))
            });
        }
    }

    /// Whether `path` is stored with Git LFS. The check runs in the background once per path and
    /// is kept until the repository next refreshes; until it answers, the path counts as not LFS.
    pub(crate) fn uses_lfs(&mut self, ctx: &egui::Context, path: &str) -> bool {
        let repo = &mut self.repos[self.active];
        if !repo.lfs_paths.contains_key(path) {
            let directory = repo.path.clone();
            let checked = path.to_string();
            let task = tools::query(ctx, &directory, move |client, dir| client.uses_lfs(&checked, dir));
            repo.lfs_paths.insert(path.to_string(), task);
        }
        matches!(repo.lfs_paths.get_mut(path).and_then(|task| task.get()), Some(Ok(true)))
    }

    pub(crate) fn confirm_discard(&mut self, entry: StatusEntry) {
        // Renames, conflicts, folders, and submodules are discarded without a saved copy.
        let undoable = entry.original_path.is_none()
            && !matches!(entry.kind, StatusKind::Conflicted | StatusKind::Renamed)
            && !entry.path.ends_with('/');
        let undo_note = if undoable {
            tr("You can undo this from the Changes panel until the file changes again.")
        } else {
            tr("This cannot be undone: renames, conflicts, folders, and submodules are discarded without a saved copy.")
        };
        let what = if entry.kind == StatusKind::Untracked {
            tr_fmt!("{path} is untracked and will be deleted. {note}", path = entry.path, note = undo_note)
        } else {
            tr_fmt!("Staged and unstaged changes to {path} are discarded. {note}", path = entry.path, note = undo_note)
        };
        self.confirm(tr("Discard changes?"), what, tr("Discard"), Pending::Discard(entry));
    }

    /// The default file name for a section's patch, such as `repo-staged.patch`.
    fn section_patch_name(&self, staged: bool) -> String {
        let folder = self.repo().map(|repo| tools::archive::folder_stem(&repo.path)).unwrap_or_else(|| "repository".into());
        format!("{folder}-{}.patch", if staged { "staged" } else { "unstaged" })
    }

    /// Asks where to save the staged or unstaged changes, or only those to `paths`, and writes the
    /// patch there. The patch is made when the person has chosen a file.
    fn save_working_patch(&mut self, staged: bool, paths: Option<Vec<String>>, include_untracked: bool, default_name: &str) {
        let Some(repo) = self.repo() else { return };
        let directory = repo.path.clone();
        let Some(file) = crate::file_dialog::save_file(tr("Save as patch"), default_name) else { return };
        match nicegit_core::GitClient::new().working_changes_patch(staged, paths.as_deref(), include_untracked, &directory) {
            Ok(patch) => match std::fs::write(&file, patch) {
                Ok(()) => {
                    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    self.notify(tr_fmt!("Saved {name}.", name = name), false);
                }
                Err(error) => self.notify(error.to_string(), true),
            },
            Err(error) => self.notify(error.to_string(), true),
        }
    }

    fn change_menu(&mut self, ui: &mut Ui, entry: &StatusEntry, staged: bool, idle: bool, snapshot: &Snapshot) {
        ui.set_min_width(230.0);
        if ui.button(tr("Ask AI")).clicked() {
            self.ask_about(format!("{:?} {:?}", entry.kind, entry.path));
            ui.close();
        }
        let repo_path = self.repo().map(|r| r.path.clone()).unwrap_or_default();
        let external = self.active_external_tools();
        if entry.kind == StatusKind::Conflicted && ui.button(format!("{}  {}", icon::GIT_DIFF, tr("Resolve conflict…"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::conflict::ConflictWindow::new(entry.path.clone())));
        }
        if entry.kind == StatusKind::Conflicted {
            match &external.merge {
                Some(name) => {
                    if ui
                        .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::GIT_DIFF, tr_fmt!("Resolve in {name}", name = name))))
                        .clicked()
                    {
                        ui.close();
                        self.open_in_merge_tool(&entry.path, ui.ctx());
                    }
                }
                None => {
                    ui.add_enabled(false, egui::Button::new(format!("{}  {}", icon::GIT_DIFF, tr("Resolve in merge tool"))))
                        .on_disabled_hover_text(tools::merge_tool_hint());
                }
            }
        }
        // Taking one side of the file, while an operation has stopped with conflicts.
        if entry.kind == StatusKind::Conflicted && snapshot.operation.is_some() {
            let (current, incoming) = tools::conflict::side_names(snapshot.operation);
            // An open conflict editor for this file may hold an unsaved result that taking a
            // side would discard, so the editor must be closed first.
            let editing = self.tools.iter().any(|tool| tool.id() == format!("conflict:{}", entry.path));
            let enabled = idle && !self.has_unsaved_editor() && !editing;
            for (side, from_incoming) in [(current, false), (incoming, true)] {
                let side = side.to_lowercase();
                let item = ui
                    .add_enabled(enabled, egui::Button::new(format!("{}  {}", icon::CHECK, tr_fmt!("Take {side} version", side = side))))
                    .on_disabled_hover_text(if editing {
                        tr("Close this file's conflict editor first")
                    } else {
                        tr("Not available right now")
                    });
                if item.clicked() {
                    ui.close();
                    let label = format!("Take {side} version");
                    let notice = tr_fmt!("Took the {side} version of {path}.", side = side, path = entry.path);
                    let path = entry.path.clone();
                    self.act(
                        &label,
                        self.guard_rewrite(move |client, repo| {
                            client.resolve_conflict_side(&path, from_incoming, repo).map(|()| Some(notice))
                        }),
                    );
                }
            }
        }
        if staged {
            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::MINUS_CIRCLE, tr("Unstage")))).clicked() {
                ui.close();
                let entry = entry.clone();
                self.act_index("Unstage", move |client, path| client.unstage(&entry, path).map(|_| None));
            }
        } else if entry.kind != StatusKind::Conflicted {
            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::PLUS_CIRCLE, tr("Stage")))).clicked() {
                ui.close();
                let path_text = entry.path.clone();
                self.act_index("Stage", move |client, path| client.stage(&path_text, path).map(|_| None));
            }
            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Discard changes…")))).clicked() {
                ui.close();
                self.confirm_discard(entry.clone());
            }
        }
        if !staged && entry.kind != StatusKind::Deleted && ui.button(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Edit file"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::editor::EditorWindow::new(repo_path.clone(), entry.path.clone())));
        }
        // A tracked file's change opens in the configured diff tool, on the side the row shows.
        if entry.kind != StatusKind::Untracked && entry.kind != StatusKind::Conflicted {
            match &external.diff {
                Some(name) => {
                    if ui.button(format!("{}  {}", icon::GIT_DIFF, tr_fmt!("Open in {name}", name = name))).clicked() {
                        ui.close();
                        self.open_in_diff_tool(&entry.path, staged);
                    }
                }
                None => {
                    ui.add_enabled(false, egui::Button::new(format!("{}  {}", icon::GIT_DIFF, tr("Open in diff tool"))))
                        .on_disabled_hover_text(tools::diff_tool_hint());
                }
            }
        }
        if ui
            .add_enabled(idle && snapshot.operation.is_none(), egui::Button::new(format!("{}  {}", icon::ARCHIVE, tr("Stash this file…"))))
            .clicked()
        {
            ui.close();
            let path_text = entry.path.clone();
            self.act("Stash file", move |client, path| {
                client
                    .save_stash_paths(std::slice::from_ref(&path_text), &format!("Changes to {path_text}"), path)
                    .map(|_| Some(tr_fmt!("Stashed {path}.", path = path_text)))
            });
        }
        // Only this file, on the side the row shows. A conflicted file has no patch that applies.
        if ui
            .add_enabled(
                idle && entry.kind != StatusKind::Conflicted,
                egui::Button::new(format!("{}  {}", icon::FLOPPY_DISK, tr("Save as patch…"))),
            )
            .clicked()
        {
            ui.close();
            // A renamed file's patch needs its source path too, or it would only add the new name.
            let mut paths = vec![entry.path.clone()];
            if staged && entry.kind == StatusKind::Renamed {
                paths.extend(entry.original_path.clone());
            }
            let name = format!("{}.patch", entry.file_name());
            self.save_working_patch(staged, Some(paths), true, &name);
        }
        self.lfs_menu_items(ui, &entry.path, idle);
        let values = crate::custom_actions::Values {
            file: entry.path.clone(),
            file_path: repo_path.join(&entry.path).display().to_string(),
            ..self.repository_values()
        };
        self.custom_actions_submenu(ui, crate::settings::ActionScope::File, &values, self.idle());
        if entry.kind == StatusKind::Untracked {
            ui.menu_button(format!("{}  {}", icon::EYE_SLASH, tr("Ignore")), |ui| {
                use nicegit_core::settings::{IgnoreRule, IgnoreScope};
                let extension = std::path::Path::new(&entry.path).extension().map(|e| e.to_string_lossy().into_owned());
                let ignore = |ui: &mut Ui, app: &mut NiceGitApp, text: String, rule: IgnoreRule, scope: IgnoreScope| {
                    if ui.add_enabled(idle, egui::Button::new(text)).clicked() {
                        ui.close();
                        let file = entry.path.clone();
                        app.act("Ignore", move |client, path| {
                            client.ignore(&file, rule, scope, path).map(|_| Some(tr("Updated the ignore rules.").into()))
                        });
                    }
                };
                ignore(ui, self, tr("This file in .gitignore").to_string(), IgnoreRule::Path, IgnoreScope::Shared);
                if let Some(extension) = &extension {
                    ignore(
                        ui,
                        self,
                        tr_fmt!("All .{extension} files in .gitignore", extension = extension),
                        IgnoreRule::FileExtension,
                        IgnoreScope::Shared,
                    );
                }
                ignore(ui, self, tr("This file on this computer only").into(), IgnoreRule::Path, IgnoreScope::Local);
            });
        }
        ui.separator();
        if entry.kind != StatusKind::Untracked && ui.button(format!("{}  {}", icon::CLOCK_COUNTER_CLOCKWISE, tr("File history"))).clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::file_history::FileHistoryWindow::new(entry.path.clone())));
        }
        if entry.kind != StatusKind::Untracked
            && entry.kind != StatusKind::Deleted
            && ui.button(format!("{}  {}", icon::USER_LIST, tr("Blame"))).clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::blame::BlameWindow::new(entry.path.clone(), None)));
        }
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy path"))).clicked() {
            ui.close();
            ui.ctx().copy_text(entry.path.clone());
        }
        let file = repo_path.join(&entry.path);
        let editor = self.settings.external_editor.trim().to_string();
        if !editor.is_empty()
            && file.is_file()
            && ui.button(format!("{}  {}", icon::CODE, tr_fmt!("Open in {editor}", editor = editor_name(&editor)))).clicked()
        {
            ui.close();
            if let Err(error) = open_in_editor(&editor, &file) {
                self.notify(error, true);
            }
        }
        if file.is_file() && ui.button(format!("{}  {}", icon::ARROW_SQUARE_OUT, tr("Open in default app"))).clicked() {
            ui.close();
            if runs_as_program(&file) {
                // Opening such a file runs it, so the person confirms first; nothing opens until they do.
                self.confirm(
                    tr("Open a program?"),
                    tr_fmt!(
                        "{file} can run as a program. Opening it lets it run with your permissions. Open it only if you trust this repository.",
                        file = entry.path
                    ),
                    tr("Open"),
                    Pending::OpenProgram { path: file.clone() },
                );
            } else {
                open_in_default_app(&file);
            }
        }
        if ui.button(format!("{}  {}", icon::FOLDER_OPEN, tr("Show in file manager"))).clicked() {
            ui.close();
            reveal(&file);
        }
    }

    fn commit_box(&mut self, ui: &mut Ui, snapshot: &Snapshot, staged: usize) {
        let c = theme::of(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::GIT_COMMIT).size(18.0).color(c.accent));
            ui.label(RichText::new(tr("Commit")).size(15.0).strong());
        });
        ui.add_space(6.0);
        // A commit made away from any branch is easily lost; outside a rebase or similar, where
        // that is expected, offer a branch first.
        if !snapshot.is_on_branch() && snapshot.head_hash.is_some() && snapshot.operation.is_none() {
            widgets::callout(
                ui,
                tr("You are not on a branch, so a commit here would belong to no branch and could be lost. Create a branch first."),
                true,
            );
            ui.add_space(4.0);
            if ui.add_enabled(self.idle(), egui::Button::new(format!("{}  {}", icon::GIT_BRANCH, tr("Create branch here…")))).clicked() {
                self.dialog = Some(crate::ui::dialogs::Dialog::input(
                    tr("New branch"),
                    tr("Create a branch at HEAD and switch to it"),
                    "",
                    crate::ui::dialogs::InputKind::CreateBranch {
                        branch: snapshot.current_branch.clone(),
                        head: snapshot.head_hash.clone(),
                    },
                ));
            }
            ui.add_space(6.0);
        }
        let can_amend = snapshot.is_on_branch() && snapshot.head_hash.is_some() && snapshot.operation.is_none();
        let head_published = self.head_published();
        // Conventional Commits help: the type menu shows when the setting is Always, or when Automatic
        // finds that the recent commits mostly follow the convention. Read from the loaded history.
        let convention = self.settings.conventional_commits;
        let convention_detected = crate::conventional::repository_uses_convention(
            snapshot.commits.iter().filter(|commit| commit.parents.len() <= 1).map(|commit| commit.subject.as_str()),
        );
        let convention_menu = match convention {
            crate::conventional::ConventionalCommits::Off => false,
            crate::conventional::ConventionalCommits::Automatic => convention_detected,
            crate::conventional::ConventionalCommits::Always => true,
        };
        let convention_hint = convention == crate::conventional::ConventionalCommits::Automatic && convention_detected;
        // The Draft button shows with the setting on and something staged. Drafting reads only, so
        // it is not blocked by a busy app; a running draft can always be stopped from its button.
        let draft_shown = self.settings.draft_with_claude && staged > 0;
        let drafting = self.draft_run.is_some();
        let draft_enabled = drafting || self.idle();
        let active_path = self.repos[self.active].path.clone();
        let draft_status = self.draft_status.clone().filter(|status| status.repo == active_path);
        let draft_question = self.draft_ready.as_ref().is_some_and(|ready| ready.repo == active_path);
        let mut draft_click = false;
        let repo = &mut self.repos[self.active];
        let path = repo.path.clone();
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(egui::Stroke::new(1.0, c.border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                if convention_menu {
                    convention_controls(ui, &mut repo.draft.summary);
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    let reserved = if draft_shown { 124.0 + 110.0 } else { 124.0 };
                    ui.add(
                        egui::TextEdit::singleline(&mut repo.draft.summary)
                            .hint_text(tr("Commit summary"))
                            .frame(egui::Frame::NONE)
                            .desired_width((ui.available_width() - reserved).max(40.0)),
                    )
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Commit summary")));
                    if draft_shown {
                        draft_click = crate::ui::ai_draft::draft_button(ui, drafting, draft_enabled);
                    }
                    // Recent summaries from this branch's history, to reuse one.
                    let mut recent: Vec<&str> = Vec::new();
                    for commit in snapshot.commits.iter().filter(|commit| commit.parents.len() <= 1) {
                        if recent.len() == 10 {
                            break;
                        }
                        if !recent.contains(&commit.subject.as_str()) {
                            recent.push(&commit.subject);
                        }
                    }
                    // Without a frame at rest, like the panel's other icon buttons.
                    let visuals = &mut ui.visuals_mut().widgets.inactive;
                    visuals.weak_bg_fill = egui::Color32::TRANSPARENT;
                    visuals.bg_stroke = egui::Stroke::NONE;
                    if !recent.is_empty() {
                        let menu = ui.menu_button(RichText::new(icon::CLOCK_COUNTER_CLOCKWISE).color(c.muted), |ui| {
                            ui.label(RichText::new(tr("Use a recent summary")).small().color(c.muted));
                            for subject in &recent {
                                if ui.add(egui::Button::new(*subject).truncate()).clicked() {
                                    repo.draft.summary = subject.to_string();
                                    ui.close();
                                }
                            }
                        });
                        menu.response
                            .on_hover_text(tr("Recent commit summaries"))
                            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Recent commit summaries")));
                    }
                    // The menu is read only while open: its identity is cached until it closes.
                    let (menu, open) = egui::containers::menu::MenuButton::new(RichText::new(icon::USERS).color(c.muted))
                        .config(
                            egui::containers::menu::MenuConfig::new()
                                .close_behavior(egui::containers::PopupCloseBehavior::CloseOnClickOutside),
                        )
                        .ui(ui, |ui| {
                            let (name, email) =
                                repo.trailer_identity.get_or_insert_with(|| nicegit_core::GitClient::new().identity(&path)).clone();
                            add_trailers_menu(ui, repo, snapshot, &name, &email);
                        });
                    if open.is_none() {
                        repo.trailer_identity = None;
                    }
                    menu.on_hover_text(tr("Add trailers")).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Add trailers")));
                    // Commit options. Kept open while toggled, like the trailers menu.
                    let gear = if repo.skip_hooks || repo.sign_override.is_some() { c.accent } else { c.muted };
                    let signing = repo.signing.filter(|setup| setup.configured);
                    let options = egui::containers::menu::MenuButton::new(RichText::new(icon::GEAR_SIX).color(gear))
                        .config(
                            egui::containers::menu::MenuConfig::new()
                                .close_behavior(egui::containers::PopupCloseBehavior::CloseOnClickOutside),
                        )
                        .ui(ui, |ui| {
                            ui.checkbox(&mut repo.skip_hooks, tr("Skip Git hooks")).on_hover_text(tr(
                                "Leave out the pre-commit and commit-msg hooks for the next commit, and the pre-push hook when committing and pushing. Resets after each commit.",
                            ));
                            // Shown only with a signing setup. It starts from commit.gpgSign each commit.
                            if let Some(setup) = signing {
                                let mut sign = repo.sign_override.unwrap_or(setup.sign_by_default);
                                if ui
                                    .checkbox(&mut sign, tr("Sign this commit"))
                                    .on_hover_text(
                                        tr("Sign the next commit, amend, or Commit and push with your signing key, or leave it unsigned. Starts from commit.gpgSign and resets after each commit."),
                                    )
                                    .changed()
                                {
                                    repo.sign_override = Some(sign);
                                }
                            }
                        })
                        .0;
                    options
                        .on_hover_text(tr("Commit options"))
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Commit options")));
                });
                // Past 50 characters, a count shows; past 72, it turns to a warning. It never blocks a commit.
                if let Some((text, over)) = crate::conventional::length_note(&repo.draft.summary) {
                    let color = if over { c.warning } else { c.muted };
                    ui.label(RichText::new(text).small().monospace().color(color));
                }
                if convention_hint && !repo.draft.summary.trim().is_empty() && crate::conventional::prefix(&repo.draft.summary).is_none() {
                    ui.label(RichText::new(tr("This repository uses Conventional Commits")).small().color(c.muted));
                }
                ui.add(
                    egui::TextEdit::multiline(&mut repo.draft.description)
                        .hint_text(tr("Description"))
                        .frame(egui::Frame::NONE)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Commit description")));
                if repo.draft_from_template.as_ref() == Some(&repo.draft) {
                    ui.label(RichText::new(tr("From commit.template")).small().color(c.muted));
                }
            });
        ui.add_space(6.0);
        if let Some(status) = &draft_status {
            crate::ui::ai_draft::draft_messages(ui, status);
        }
        let draft_answer = if draft_question { crate::ui::ai_draft::replace_question(ui) } else { None };
        let mut amend = repo.amend;
        let amend_changed = crate::tools::widgets::checkbox(ui, can_amend, &mut amend, tr("Amend last commit")).changed();
        if amend && head_published {
            widgets::callout(
                ui,
                tr("The last commit is already on a remote. Amending rewrites it, so others who pulled it will need to reconcile."),
                true,
            );
        }
        if amend_changed {
            self.repos[self.active].amend = amend;
            // An untouched commit template gives way to the last commit's message, as an empty draft does.
            let repo = &self.repos[self.active];
            let replaceable = repo.draft.is_empty() || repo.draft_from_template.as_ref() == Some(&repo.draft);
            if amend && replaceable {
                if let (Some(head), Some(repo)) = (snapshot.head_hash.clone(), self.repo()) {
                    if let Ok(message) = nicegit_core::GitClient::new().commit_message(&head, &repo.path) {
                        self.repos[self.active].draft = crate::settings::Draft::from_message(&message);
                        self.repos[self.active].draft_from_template = None;
                    }
                }
            }
        }
        ui.add_space(6.0);
        // Changes to the draft are made here, once the borrows of the repository above have ended.
        if draft_click {
            if drafting {
                self.cancel_draft();
            } else {
                let ctx = ui.ctx().clone();
                self.start_draft(&ctx);
            }
        }
        if let Some(replace) = draft_answer {
            self.answer_draft(replace);
        }
        let repo = &self.repos[self.active];
        let conflicts = snapshot.status.iter().filter(|e| e.kind == nicegit_core::StatusKind::Conflicted).count();
        let text: String = if conflicts > 0 {
            tr_count("Resolve {count} conflict to commit", "Resolve {count} conflicts to commit", conflicts)
        } else if staged == 0 && !repo.amend && !self.settings.hide_guidance {
            tr("Stage files to commit").into()
        } else if repo.draft.summary.trim().is_empty() {
            tr("Write a summary to commit").into()
        } else if repo.draft_is_untouched_template() {
            tr("Fill in the template to commit").into()
        } else if repo.amend {
            tr("Amend last commit").into()
        } else if staged == 0 {
            tr("Stage files to commit").into()
        } else {
            let template = tr_count("Commit {count} file to {branch}", "Commit {count} files to {branch}", staged);
            fill(&template, &[("branch", snapshot.current_branch.clone())])
        };
        let label = format!("{}  {text}", icon::CHECK_CIRCLE);
        let enabled = self.can_commit();
        // Outlined and centred even while disabled, so it reads as the commit button rather
        // than another text field.
        let button = egui::Button::new(RichText::new(label).strong().color(if enabled { c.accent_text } else { c.muted }))
            .fill(if enabled { c.accent } else { ui.visuals().widgets.inactive.weak_bg_fill })
            .stroke(egui::Stroke::new(1.0, if enabled { c.accent } else { c.border }))
            .min_size(egui::vec2(ui.available_width(), 36.0));
        let clicked = ui
            .with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| ui.add_enabled(enabled, button))
            .inner
            .on_hover_text("Ctrl/Cmd-Enter")
            .clicked();
        // Who the commit will be made as, from the identity read with the snapshot.
        match self.repos[self.active].identity.clone() {
            Some((name, email)) if !name.is_empty() && !email.is_empty() => {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| {
                    let identity = tr_fmt!("Committing as {name} <{email}>", name = name, email = email);
                    ui.add(egui::Label::new(RichText::new(&identity).small().color(c.muted)).truncate()).on_hover_text(identity);
                });
            }
            Some(_) => {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(tr("No Git identity set. Choose one under Identity in the repository menu."))
                            .small()
                            .color(c.warning),
                    );
                });
            }
            None => {}
        }
        if self.repos[self.active].skip_hooks {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| {
                ui.label(RichText::new(tr("Git hooks are skipped for this commit")).small().color(c.muted));
            });
        }
        if clicked {
            self.commit();
        }
        // With a summary written but nothing staged, everything can be staged and committed at once.
        if self.can_stage_all_and_commit() {
            ui.add_space(4.0);
            let changes = snapshot.status.len();
            let text = RichText::new(format!("{}  {}", icon::CHECK_CIRCLE, tr_fmt!("Stage all {changes} and commit", changes = changes)))
                .color(c.accent);
            let button = egui::Button::new(text)
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::new(1.0, c.accent))
                .min_size(egui::vec2(ui.available_width(), 28.0));
            let all = ui
                .with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| ui.add(button))
                .inner
                .on_hover_text(tr("Stage every change, as Stage All Changes does, then commit"));
            if all.clicked() {
                self.stage_all_and_commit();
            }
        }
        // Committing and pushing in one step, for a branch that already has an upstream.
        if let (Some(upstream), false) = (snapshot.upstream.as_deref(), self.repos[self.active].amend) {
            ui.add_space(4.0);
            let enabled = self.can_commit_and_push();
            // The upstream is in the tooltip, so a long branch name cannot widen the panel.
            let text = RichText::new(format!("{}  {}", icon::ARROW_LINE_UP, tr("Commit and push"))).color(if enabled {
                c.accent
            } else {
                c.muted
            });
            let button = egui::Button::new(text)
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::new(1.0, if enabled { c.accent } else { c.border }))
                .min_size(egui::vec2(ui.available_width(), 28.0));
            let push = ui
                .with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| ui.add_enabled(enabled, button))
                .inner
                .on_hover_text(if self.repos[self.active].skip_hooks {
                    tr_fmt!(
                        "Commit, then push to {upstream} (Shift-Ctrl/Cmd-Enter). Git hooks are skipped for the commit and the push.",
                        upstream = upstream
                    )
                } else {
                    tr_fmt!("Commit, then push to {upstream} (Shift-Ctrl/Cmd-Enter)", upstream = upstream)
                });
            if push.clicked() {
                self.commit_and_push();
            }
        }
    }

    /// Whether HEAD is already on a remote-tracking branch, judged from the loaded history.
    pub(crate) fn head_published(&self) -> bool {
        let Some(snapshot) = self.snapshot() else { return false };
        let Some(head) = &snapshot.head_hash else { return false };
        let mut tips = snapshot.branches.iter().filter(|b| b.is_remote).map(|remote| remote.tip.as_str()).peekable();
        tips.peek().is_some() && any_reaches(&snapshot.commits, tips, head)
    }
}

/// Whether `target` is reachable from any of `tips` in the loaded commits. Called every frame, so it
/// walks the history once from all the tips together: walking it once per remote branch took most
/// of each frame in a repository with thousands of branches.
fn any_reaches<'a>(commits: &'a [nicegit_core::Commit], tips: impl Iterator<Item = &'a str>, target: &str) -> bool {
    let by_hash: std::collections::HashMap<&str, &nicegit_core::Commit> = commits.iter().map(|c| (c.hash.as_str(), c)).collect();
    let mut stack: Vec<&str> = tips.collect();
    let mut seen = std::collections::HashSet::new();
    while let Some(hash) = stack.pop() {
        if hash == target {
            return true;
        }
        if seen.insert(hash) {
            if let Some(commit) = by_hash.get(hash) {
                stack.extend(commit.parents.iter().map(String::as_str));
            }
        }
    }
    false
}

/// The Conventional Commits controls above the summary: a type menu, then the scope and Breaking for
/// the chosen type. Each one rewrites the summary's prefix, which stays the only copy of the message.
fn convention_controls(ui: &mut Ui, summary: &mut String) {
    use crate::conventional::{prefix, with_prefix};
    let c = theme::of(ui);
    let current = prefix(summary);
    let kind = current.as_ref().map(|prefix| prefix.kind);
    let scope = current.as_ref().and_then(|prefix| prefix.scope.clone()).unwrap_or_default();
    let breaking = current.as_ref().is_some_and(|prefix| prefix.breaking);
    ui.horizontal(|ui| {
        let mut chosen = None;
        // Kept open while the summary is edited, like the trailers menu beside it.
        let (menu, _) =
            egui::containers::menu::MenuButton::new(RichText::new(format!("{}  {}", kind.unwrap_or(tr("Type")), icon::CARET_DOWN)).small())
                .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::containers::PopupCloseBehavior::CloseOnClickOutside))
                .ui(ui, |ui| {
                    for (name, description) in crate::conventional::TYPES {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(kind == Some(name), name).clicked() {
                                chosen = Some(name);
                                ui.close();
                            }
                            ui.label(RichText::new(description).small().color(c.muted));
                        });
                    }
                });
        menu.on_hover_text(tr("Commit type")).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Commit type")));
        if let Some(name) = chosen {
            let next = with_prefix(summary.as_str(), name, Some(&scope), breaking);
            *summary = next;
        }
        // While the field has focus it keeps what is typed, so a trailing space survives until the next
        // character; otherwise it shows the scope the summary holds.
        let scope_id = ui.scope_id().with("commit_scope_text");
        let focused = ui.ctx().memory(|memory| memory.has_focus(scope_id));
        let mut text =
            if focused { ui.ctx().data(|data| data.get_temp::<String>(scope_id)).unwrap_or_else(|| scope.clone()) } else { scope.clone() };
        let field =
            ui.add_enabled(kind.is_some(), egui::TextEdit::singleline(&mut text).id(scope_id).hint_text(tr("scope")).desired_width(80.0));
        let changed = field.changed();
        field
            .on_disabled_hover_text(tr("Choose a type first"))
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, kind.is_some(), tr("Commit scope")));
        if let Some(kind) = kind {
            if changed {
                let next = with_prefix(summary.as_str(), kind, Some(&text), breaking);
                *summary = next;
            }
        }
        ui.ctx().data_mut(|data| data.insert_temp(scope_id, text));
        let mut breaking_now = breaking;
        let toggled = widgets::checkbox(ui, kind.is_some(), &mut breaking_now, tr("Breaking")).changed();
        if let (Some(kind), true) = (kind, toggled) {
            let next = with_prefix(summary.as_str(), kind, Some(&scope), breaking_now);
            *summary = next;
        }
    });
}

/// The Add trailers menu: Signed-off-by from the Git identity, and Co-authored-by for recent
/// authors. Each row toggles its line in the description, so the text shows what will be
/// committed. The menu stays open while several rows are toggled.
fn add_trailers_menu(ui: &mut Ui, repo: &mut Repo, snapshot: &Snapshot, name: &str, email: &str) {
    let c = theme::of(ui);
    let (name, email) = (name.trim(), email.trim());
    let identity_set = !name.is_empty() && !email.is_empty();
    // Headed like the co-author list below, so the row says which line it adds.
    ui.label(RichText::new("Signed-off-by").small().color(c.muted));
    let signed_off = format!("Signed-off-by: {name} <{email}>");
    let on = identity_set && repo.draft.has_trailer(&signed_off);
    let label = signed_off.clone();
    let response = ui
        .add_enabled(identity_set, egui::Button::new(trailer_row(on, &format!("{name} <{email}>"))).truncate())
        .on_disabled_hover_text(tr("Set your Git name and email first"));
    response.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, identity_set, label.clone()));
    if response.clicked() {
        repo.draft.toggle_trailer(&signed_off);
    }

    ui.separator();
    ui.label(RichText::new("Co-authored-by").small().color(c.muted));
    // Recent distinct authors, most recent first, leaving out the current user and bots.
    let current = email.to_lowercase();
    let mut seen = std::collections::HashSet::new();
    let mut authors: Vec<(String, String)> = Vec::new();
    for commit in &snapshot.commits {
        if authors.len() == 20 {
            break;
        }
        let (author, address) = (commit.author_name.trim(), commit.author_email.trim());
        if author.is_empty() || address.is_empty() {
            continue;
        }
        let key = address.to_lowercase();
        if !seen.insert(key.clone()) || key == current || is_bot(author, &key) {
            continue;
        }
        authors.push((author.to_string(), address.to_string()));
    }
    if authors.is_empty() {
        ui.label(RichText::new(tr("No other authors in the loaded history")).small().color(c.muted));
        return;
    }
    if authors.len() > 8 {
        ui.add(egui::TextEdit::singleline(&mut repo.trailer_filter).hint_text(tr("Filter authors")).desired_width(220.0))
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter authors")));
    }
    let needle = repo.trailer_filter.trim().to_lowercase();
    let shown: Vec<&(String, String)> = authors
        .iter()
        .filter(|(author, address)| needle.is_empty() || format!("{author} <{address}>").to_lowercase().contains(&needle))
        .collect();
    if shown.is_empty() {
        ui.label(RichText::new(tr("No authors match")).small().color(c.muted));
    }
    for (author, address) in shown {
        let text = format!("{author} <{address}>");
        let trailer = format!("Co-authored-by: {text}");
        let on = repo.draft.has_trailer(&trailer);
        let label = trailer.clone();
        let response = ui.add(egui::Button::new(trailer_row(on, &text)).truncate());
        response.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, label.clone()));
        if response.clicked() {
            repo.draft.toggle_trailer(&trailer);
        }
    }
}

/// A menu row's text, led by a check when the row's trailer is in the description.
fn trailer_row(on: bool, text: &str) -> String {
    format!("{}  {text}", if on { icon::CHECK } else { "   " })
}

/// Bot accounts that should not be offered as co-authors: GitHub's bot noreply addresses and
/// the GitHub Actions identity. `email` is lower-cased.
fn is_bot(name: &str, email: &str) -> bool {
    (email.contains("noreply@github.com") && name.contains("[bot]")) || email.contains("github-actions")
}

/// A size in whole megabytes, as file sizes are usually given.
fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes / 1_000_000)
}

/// The number of changed files above which the Changes panel offers a filter.
const FILTER_FROM: usize = 5;

/// The height of a changed file's row. Rows also sit a line's spacing apart, which egui adds.
const ROW_HEIGHT: f32 = 28.0;

/// The text a changed file's row shows: its label, led by a rename's original name.
fn row_text(entry: &StatusEntry, label: &str) -> String {
    match &entry.original_path {
        Some(original) if entry.kind == StatusKind::Renamed => {
            format!("{} {} {label}", original.rsplit('/').next().unwrap_or(original), egui_phosphor::regular::ARROW_RIGHT)
        }
        _ => label.to_string(),
    }
}

/// One section's file list: a scroll area `height` tall, however long the list.
fn list_area(ui: &mut Ui, id: &str, height: f32, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        // A solid bar rather than egui's floating one, which fades out until hovered.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).min_scrolled_height(height).max_height(height).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 2, bottom: 4 }).show(ui, add);
        });
    });
}

/// Whether a changed file matches the Changes panel's filter. Every whitespace-separated term must
/// appear, ignoring case, in the file's path or, for a rename or copy, in its original path. An
/// empty filter matches every file.
pub(crate) fn matches_filter(entry: &StatusEntry, filter: &str) -> bool {
    let path = entry.path.to_lowercase();
    let original = entry.original_path.as_deref().map(str::to_lowercase);
    filter.split_whitespace().all(|term| {
        let term = term.to_lowercase();
        path.contains(&term) || original.as_deref().is_some_and(|original| original.contains(&term))
    })
}

/// Temporary context data: whether the filter field had focus when the panel was last drawn, and
/// whether a shortcut asked for it to be focused. Egui drops a field's focus on Escape before the
/// shortcuts run, so the state from the previous frame is what tells Escape to clear the field.
fn filter_focus_key() -> egui::Id {
    egui::Id::unique("changes_filter_focused")
}

fn filter_focus_request_key() -> egui::Id {
    egui::Id::unique("changes_filter_focus_request")
}

/// Whether the filter field had focus when the Changes panel was drawn in the previous pass. A
/// panel that was not drawn then, because an inspector took its place, counts as unfocused.
pub(crate) fn filter_had_focus(ctx: &egui::Context) -> bool {
    let current = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<(u64, bool)>(filter_focus_key())).is_some_and(|(pass, focused)| focused && pass + 1 >= current)
}

/// Asks the Changes panel to show the filter field and focus it on the next frame.
pub(crate) fn request_filter_focus(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(filter_focus_request_key(), true));
}

/// Takes a pending request to focus the filter field.
fn filter_focus_requested(ctx: &egui::Context) -> bool {
    let requested = ctx.data(|data| data.get_temp::<bool>(filter_focus_request_key())).unwrap_or(false);
    if requested {
        ctx.data_mut(|data| data.insert_temp(filter_focus_request_key(), false));
    }
    requested
}

/// How many lines a file's change adds and removes, laid out from the right.
pub(crate) fn line_count(ui: &mut Ui, count: LineCount) {
    let c = theme::of(ui);
    ui.add_space(4.0);
    let (text, tip) = match count {
        LineCount::Binary => (RichText::new(tr("binary")).small().color(c.muted), tr("A binary file has no lines").to_string()),
        LineCount::Text { added, removed } => {
            let tip = format!(
                "{}, {}",
                tr_count("{count} line added", "{count} lines added", added),
                tr_count("{count} line removed", "{count} lines removed", removed)
            );
            // Right to left: the removed count sits to the right of the added one.
            if removed > 0 {
                ui.label(RichText::new(format!("−{removed}")).small().monospace().color(c.removed)).on_hover_text(&tip);
            }
            if added == 0 && removed > 0 {
                return;
            }
            (RichText::new(format!("+{added}")).small().monospace().color(c.added), tip)
        }
    };
    ui.label(text).on_hover_text(tip);
}

fn sorted(mut entries: Vec<StatusEntry>) -> Vec<StatusEntry> {
    entries.sort_by_key(|a| a.path.to_lowercase());
    entries
}

#[cfg(test)]
thread_local! {
    /// What interface tests asked the file manager to show, instead of opening its windows.
    pub static REVEALED: std::cell::RefCell<Vec<std::path::PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Files the interface asked the system to open, recorded under test instead of opened.
    pub static OPENED: std::cell::RefCell<Vec<std::path::PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Files the interface asked an external editor to open, with its command, under test.
    pub static EDITED: std::cell::RefCell<Vec<(String, std::path::PathBuf)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Web addresses the interface asked the browser to open, recorded under test instead.
    pub static OPENED_URLS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Shows a file in the platform's file manager.
/// Opens a file in the app the system uses for its type. `path` is absolute, so no file name
/// can be read as an option.
pub fn open_in_default_app(path: &std::path::Path) {
    #[cfg(test)]
    OPENED.with(|opened| opened.borrow_mut().push(path.to_path_buf()));
    #[cfg(all(not(test), target_os = "macos"))]
    let _ = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(not(test), target_os = "windows"))]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(all(not(test), unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

/// What to call an external editor command in menus: a well-known editor's name, or the
/// program's own name.
pub fn editor_name(command: &str) -> String {
    let program = command.split_whitespace().next().unwrap_or_default();
    let base = std::path::Path::new(program).file_stem().and_then(|stem| stem.to_str()).unwrap_or(program);
    match base {
        "code" => "VS Code".into(),
        "code-insiders" => "VS Code Insiders".into(),
        "cursor" => "Cursor".into(),
        "zed" => "Zed".into(),
        "subl" => "Sublime Text".into(),
        "idea" => "IntelliJ IDEA".into(),
        "mate" => "TextMate".into(),
        "nova" => "Nova".into(),
        other => other.to_string(),
    }
}

/// Opens a file with the external editor `command`: its first word is the program, later words
/// are passed before the file's absolute path. The program is looked up on NiceGit's search
/// path, which includes common install folders an app opened from the desktop may not inherit.
pub fn open_in_editor(command: &str, file: &std::path::Path) -> Result<(), String> {
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else { return Err("Set an external editor in Settings first.".into()) };
    let arguments: Vec<&str> = words.collect();
    #[cfg(test)]
    {
        let _ = (program, &arguments);
        EDITED.with(|edited| edited.borrow_mut().push((command.to_string(), file.to_path_buf())));
        Ok(())
    }
    #[cfg(not(test))]
    std::process::Command::new(program)
        .args(&arguments)
        .arg(file)
        .env("PATH", nicegit_core::runner::search_path())
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|error| format!("Could not start {}: {error}", editor_name(command)))
}

/// The longest web address `open_url` will open.
const MAX_URL_LENGTH: usize = 2048;

/// Whether `url` may be opened in a browser: an `https://` address whose host is letters, digits,
/// dots and hyphens, with no user name, password or port, no whitespace or control characters, and
/// at most `MAX_URL_LENGTH` bytes. Anything else is refused, so a link that comes from repository text
/// cannot name another scheme or hide a different host behind a user name.
pub fn is_openable_url(url: &str) -> bool {
    const SCHEME: &str = "https://";
    if url.len() > MAX_URL_LENGTH || !url.starts_with(SCHEME) || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let rest = &url[SCHEME.len()..];
    // The host ends at the first `/`, `?` or `#`; a `@` or `\\` before it is refused by the character check.
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // A self-hosted forge may use a port: `host:8443`, digits only.
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && port.is_none_or(|port| !port.is_empty() && port.len() <= 5 && port.chars().all(|c| c.is_ascii_digit()))
}

/// Opens a web address in the default browser. Only addresses that pass `is_openable_url` are opened;
/// every link in the app goes through here.
pub fn open_url(url: &str) {
    if !is_openable_url(url) {
        return;
    }
    #[cfg(test)]
    OPENED_URLS.with(|opened| opened.borrow_mut().push(url.to_string()));
    #[cfg(all(not(test), target_os = "macos"))]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(not(test), target_os = "windows"))]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(all(not(test), unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// File extensions whose files start a program when opened, as scripts, installers, launchers or
/// packages the system runs.
const PROGRAM_EXTENSIONS: &[&str] = &[
    "command",
    "tool",
    "app",
    "sh",
    "bash",
    "zsh",
    "csh",
    "ksh",
    "fish",
    "py",
    "pl",
    "rb",
    "js",
    "jar",
    "bat",
    "cmd",
    "com",
    "exe",
    "msi",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "wsf",
    "wsh",
    "scr",
    "lnk",
    "url",
    "pif",
    "reg",
    "hta",
    "cpl",
    "pkg",
    "mpkg",
    "workflow",
    "scpt",
    "applescript",
    "terminal",
    "desktop",
    "appimage",
    "run",
    "bin",
    "dmg",
];

/// Whether opening `path` may run a program: its extension is one of `PROGRAM_EXTENSIONS` (in any
/// letter case), or it has an executable bit on Unix. Such a file asks for confirmation first.
pub fn runs_as_program(path: &std::path::Path) -> bool {
    let by_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PROGRAM_EXTENSIONS.iter().any(|known| ext.eq_ignore_ascii_case(known)));
    by_extension || has_executable_bit(path)
}

#[cfg(unix)]
fn has_executable_bit(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn has_executable_bit(_path: &std::path::Path) -> bool {
    false
}

pub fn reveal(path: &std::path::Path) {
    let target = if path.exists() { path.to_path_buf() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_default() };
    #[cfg(test)]
    REVEALED.with(|revealed| revealed.borrow_mut().push(target));
    #[cfg(all(not(test), target_os = "macos"))]
    let _ = std::process::Command::new("open").arg("-R").arg(&target).spawn();
    #[cfg(all(not(test), target_os = "windows"))]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", target.display())).spawn();
    #[cfg(all(not(test), unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(target.parent().unwrap_or(&target)).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str) -> StatusEntry {
        StatusEntry { path: path.into(), original_path: None, kind: StatusKind::Modified, index_status: ' ', work_tree_status: 'M' }
    }

    #[test]
    fn filter_empty_matches_everything() {
        assert!(matches_filter(&entry("src/app.rs"), ""));
        assert!(matches_filter(&entry("src/app.rs"), "   "));
    }

    #[test]
    fn filter_is_case_insensitive() {
        assert!(matches_filter(&entry("docs/Guide.md"), "guide"));
        assert!(matches_filter(&entry("docs/guide.md"), "GUIDE.MD"));
        assert!(!matches_filter(&entry("docs/guide.md"), "readme"));
    }

    #[test]
    fn filter_needs_every_term() {
        let file = entry("src/app/test_utils.rs");
        assert!(matches_filter(&file, "src test"));
        assert!(matches_filter(&file, "  test   utils  "));
        assert!(!matches_filter(&file, "src docs"));
    }

    #[test]
    fn filter_matches_a_rename_by_its_original_path() {
        let renamed = StatusEntry {
            path: "lib/new_name.rs".into(),
            original_path: Some("src/old_name.rs".into()),
            kind: StatusKind::Renamed,
            index_status: 'R',
            work_tree_status: ' ',
        };
        assert!(matches_filter(&renamed, "old_name"));
        assert!(matches_filter(&renamed, "lib old"), "terms can match the path and the original in turn");
        assert!(!matches_filter(&renamed, "missing"));
    }

    #[test]
    fn filter_matches_paths_with_spaces() {
        let file = entry("notes/my file.txt");
        assert!(matches_filter(&file, "my file"));
        assert!(matches_filter(&file, "file.txt"));
        assert!(!matches_filter(&file, "other"));
    }

    #[test]
    fn filter_matches_unicode_ignoring_case() {
        let file = entry("café/Ünïcode.txt");
        assert!(matches_filter(&file, "ünï"));
        assert!(matches_filter(&file, "ÜNÏCODE"));
        assert!(matches_filter(&file, "CAFÉ"));
    }
}

#[cfg(test)]
mod reach_tests {
    use super::any_reaches;
    use nicegit_core::Commit;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            short_hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            refs: Vec::new(),
            subject: String::new(),
            author_name: String::new(),
            author_email: String::new(),
            relative_date: String::new(),
            commit_time: None,
        }
    }

    #[test]
    fn a_commit_is_published_when_any_remote_tip_reaches_it() {
        // c3 merges c2 and b1; c1 is the root.
        let commits = [commit("c3", &["c2", "b1"]), commit("c2", &["c1"]), commit("b1", &["c1"]), commit("c1", &[])];
        assert!(any_reaches(&commits, ["b1"].into_iter(), "c1"), "an ancestor of one tip");
        assert!(any_reaches(&commits, ["x", "c3"].into_iter(), "b1"), "through a merge, from the second tip");
        assert!(!any_reaches(&commits, ["b1", "c2"].into_iter(), "c3"), "a descendant is not reached");
        assert!(!any_reaches(&commits, std::iter::empty(), "c1"), "no tips reach nothing");
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;

    #[test]
    fn ordinary_https_links_are_opened() {
        assert!(is_openable_url("https://github.com/acme/widgets/issues/42"));
        assert!(is_openable_url("https://example.atlassian.net/browse/JIRA-7"));
        assert!(is_openable_url("https://gitlab.com/octo/group/-/merge_requests/12?tab=notes#note_3"));
        assert!(is_openable_url("https://dev.azure.com/acme/_git/repo?path=/src/main.rs&version=GBmain"));
        assert!(is_openable_url("https://git.example.com:8443/acme/widgets/pulls/3"));
        assert!(!is_openable_url("https://git.example.com:/acme"));
        assert!(!is_openable_url("https://git.example.com:84a3/acme"));
        assert!(!is_openable_url("https://evil.com:80@good.com/"));
    }

    #[test]
    fn other_schemes_are_refused() {
        assert!(!is_openable_url("http://example.com/"));
        assert!(!is_openable_url("javascript:alert(1)"));
        assert!(!is_openable_url("file:///etc/passwd"));
        assert!(!is_openable_url("file://evil.com/share"));
        assert!(!is_openable_url("ssh://git@github.com/acme/widgets"));
        assert!(!is_openable_url("mailto:someone@example.com"));
        assert!(!is_openable_url("//evil.com/x"));
        assert!(!is_openable_url(""));
    }

    #[test]
    fn user_names_and_passwords_in_the_host_are_refused() {
        assert!(!is_openable_url("https://github.com@evil.com/"), "the browser would go to evil.com");
        assert!(!is_openable_url("https://user:secret@example.com/"));
        assert!(!is_openable_url("https://@example.com"));
        assert!(!is_openable_url("https://evil.com\\@good.com"), "a backslash can change which host a browser reads");
    }

    #[test]
    fn whitespace_and_control_characters_are_refused() {
        assert!(!is_openable_url("https://good.com/a b"));
        assert!(!is_openable_url("https://good.com/\nhere"));
        assert!(!is_openable_url("https://good.com/\rx"));
        assert!(!is_openable_url("https://good.com/\u{7}"));
        assert!(!is_openable_url("https://good.com/\t"));
        assert!(!is_openable_url("https://good.com\n@evil.com"));
    }

    #[test]
    fn a_host_must_be_present_and_made_of_plain_characters() {
        assert!(!is_openable_url("https://"));
        assert!(!is_openable_url("https:///path"));
        assert!(!is_openable_url("https://exa_mple.com/"));
        assert!(!is_openable_url("https://ex%41mple.com/"));
    }

    #[test]
    fn addresses_are_limited_to_2048_bytes() {
        let longest = format!("https://a.com/{}", "x".repeat(MAX_URL_LENGTH - "https://a.com/".len()));
        assert_eq!(longest.len(), MAX_URL_LENGTH);
        assert!(is_openable_url(&longest));
        assert!(!is_openable_url(&format!("{longest}x")));
    }

    #[test]
    fn files_that_can_start_a_program_are_recognised_in_any_case() {
        for name in ["setup.command", "SETUP.SH", "run.py", "tool.exe", "install.MSI", "shortcut.lnk", "image.dmg", "x.AppImage"] {
            assert!(runs_as_program(std::path::Path::new(name)), "{name} can run");
        }
        for name in ["notes.txt", "readme.md", "archive.zip", "photo.png", "noextension"] {
            assert!(!runs_as_program(std::path::Path::new(name)), "{name} is only data");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_with_an_executable_bit_is_recognised_whatever_its_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("data");
        let runnable = dir.path().join("tool-without-extension");
        std::fs::write(&plain, "x").unwrap();
        std::fs::write(&runnable, "x").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&runnable, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!runs_as_program(&plain));
        assert!(runs_as_program(&runnable));
    }
}
