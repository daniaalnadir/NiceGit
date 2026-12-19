use std::path::PathBuf;

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::models::short;
use nicegit_core::parsers::Tracking;
use nicegit_core::signature::CommitSignature;
use nicegit_core::{Branch, GitClient, MergeStyle, ResetMode, Snapshot, TagDetails};

use crate::app::{NiceGitApp, Selection};
use crate::i18n::{tr, tr_count, tr_fmt};
use crate::theme;
use crate::tools::{self, widgets, Task};
use crate::ui::branch_checks::{self, Dot, DOT_SPACE};
use crate::ui::dialogs::{Dialog, InputKind, Pending};
use crate::ui::history::{self, DraggedCommits};

/// A collapsible sidebar section: icon, uppercase title, and a count.
pub(crate) fn section<R>(ui: &mut Ui, id: &str, glyph: &str, title: &str, count: usize, open: bool, add: impl FnOnce(&mut Ui) -> R) {
    section_with_action(ui, id, glyph, title, count, open, None, add);
}

/// A collapsible section, as `section`, whose header also has a small button at its right. `action`
/// is the button's icon, its hover text, and whether it is enabled. Returns whether it was clicked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn section_with_action<R>(
    ui: &mut Ui,
    id: &str,
    glyph: &str,
    title: &str,
    count: usize,
    open: bool,
    action: Option<(&str, &str, bool)>,
    add: impl FnOnce(&mut Ui) -> R,
) -> bool {
    let c = theme::of(ui);
    let id = ui.make_persistent_id(id);
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let mut action_clicked = false;
    let header = ui.horizontal(|ui| {
        let caret = if state.is_open() { icon::CARET_DOWN } else { icon::CARET_RIGHT };
        let response = ui.add(
            egui::Button::new(RichText::new(format!("{caret}  {glyph}  {}", title.to_uppercase())).small().strong().color(c.muted))
                .frame(false),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(6.0);
            if let Some((action_glyph, hover, enabled)) = action {
                action_clicked = widgets::icon_button(ui, action_glyph, hover, enabled).clicked();
            }
            // An empty section has nothing to highlight, so its zero is faint. Counts share the
            // sidebar's typeface, so they read as part of the header rather than as code.
            let count_color = if count == 0 { c.muted.gamma_multiply(0.6) } else { c.accent };
            ui.label(RichText::new(count.to_string()).small().color(count_color));
        });
        response
    });
    if header.inner.clicked() {
        state.toggle(ui);
    }
    state.show_body_unindented(ui, |ui| {
        ui.add_space(2.0);
        add(ui);
        ui.add_space(4.0);
    });
    // Sections are set apart by space rather than rules, so the sidebar reads as one surface.
    ui.add_space(8.0);
    action_clicked
}

/// An action inside a section, drawn as a quiet link with an icon rather than a framed button,
/// so an empty section reads as one calm line instead of a control.
pub(crate) fn section_link(ui: &mut Ui, glyph: &str, text: &str) -> egui::Response {
    let c = theme::of(ui);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        let response = ui.add(egui::Button::new(RichText::new(format!("{glyph}  {text}")).small().color(c.accent)).frame(false));
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// The height of a sidebar row.
const ROW_HEIGHT: f32 = 26.0;

/// Reserves an off-screen row's space without drawing it, and says whether it did. A repository
/// with thousands of branches otherwise builds every row each frame. The clip rect is tested
/// rather than `is_rect_visible`, which reports everything invisible in a pass egui discards.
fn skipped_off_screen(ui: &mut Ui) -> bool {
    let next = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), ROW_HEIGHT));
    if ui.clip_rect().expand(ROW_HEIGHT * 4.0).intersects(next) {
        return false;
    }
    ui.allocate_exact_size(next.size(), egui::Sense::hover());
    true
}

/// A sidebar row: icon, label, optional trailing text, and an optional marker just before the
/// trailing text. Returns the row's response.
fn row(
    ui: &mut Ui,
    glyph: &str,
    glyph_color: egui::Color32,
    text: RichText,
    trailing: Option<RichText>,
    marker: Option<RichText>,
    selected: bool,
) -> egui::Response {
    row_with_dot(ui, glyph, glyph_color, text, trailing, marker, selected, None).0
}

/// A sidebar row, as `row`, with an optional check dot just after the name. Returns the row's
/// response, and the dot's when there is one.
#[allow(clippy::too_many_arguments)]
fn row_with_dot(
    ui: &mut Ui,
    glyph: &str,
    glyph_color: egui::Color32,
    text: RichText,
    trailing: Option<RichText>,
    marker: Option<RichText>,
    selected: bool,
    dot: Option<(&Dot, egui::Id)>,
) -> (egui::Response, Option<egui::Response>) {
    let c = theme::of(ui);
    let height = ROW_HEIGHT;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click_and_drag());
    if selected {
        ui.painter().rect_filled(rect.shrink2(egui::vec2(6.0, 1.0)), 6.0, c.card_bg);
    } else if response.hovered() {
        ui.painter().rect_filled(rect.shrink2(egui::vec2(6.0, 1.0)), 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(14.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.label(RichText::new(glyph).color(glyph_color));
    let mut dot_response = None;
    if trailing.is_some() || marker.is_some() || dot.is_some() {
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(trailing) = trailing {
                ui.label(trailing);
            }
            if let Some(marker) = marker {
                ui.label(marker);
            }
            // The dot sits between the name and the markers, so it is laid out before the name.
            if let Some((dot, id)) = dot {
                let (slot, _) = ui.allocate_exact_size(egui::vec2(DOT_SPACE, 16.0), egui::Sense::hover());
                dot_response = Some(branch_checks::show_dot(ui, slot.center(), id, dot, &c));
            }
            // The name takes the space left over, starting at the left like rows without markers.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(text).truncate().selectable(false));
            });
        });
    } else {
        child.add(egui::Label::new(text).truncate().selectable(false));
    }
    (response, dot_response)
}

/// The hover text of an annotated tag: its name, then its tagger and date, then its message.
fn annotated_tag_text(tag: &str, details: &TagDetails) -> String {
    let mut text = tag.to_string();
    let mut who_when = Vec::new();
    if !details.tagger.is_empty() {
        who_when.push(details.tagger.clone());
    }
    if let Some(date) = details.date {
        who_when.push(tools::blame::relative_time(date));
    }
    if !who_when.is_empty() {
        text.push('\n');
        text.push_str(&who_when.join(" · "));
    }
    if !details.message.is_empty() {
        text.push_str("\n\n");
        text.push_str(&details.message);
    }
    text
}

/// The line that shows a signed tag's signature: its status, the signer when Git named one, and
/// the problem on its own line when Git reported one.
fn tag_signature_text(signature: &CommitSignature) -> String {
    let signer = if signature.signer.is_empty() { String::new() } else { format!(" — {}", signature.signer) };
    // Each title already names the signature, so the line needs no label of its own.
    let mut text = format!("{}{signer}", signature.status.tag_title());
    if let Some(problem) = &signature.problem {
        text.push('\n');
        text.push_str(problem);
    }
    text
}

impl NiceGitApp {
    pub fn sidebar(&mut self, ui: &mut Ui) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let c = theme::of(ui);
        egui::Panel::bottom("sidebar_footer").frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("NiceGit").small().strong().color(c.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icon::GEAR, tr("Settings"), true).clicked() {
                        self.show_settings = true;
                    }
                    self.help_button(ui);
                });
            });
        });
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 12, bottom: 0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                // With the repositories column hidden, its toggle sits here, top left, where the column's
                // own Hide button was, so open tabs and recent repositories are one click away.
                if !self.desk_panels(ui.ctx().content_rect().width()).0 {
                    if widgets::framed_icon_button(ui, icon::SIDEBAR_SIMPLE, tr("Show repositories"), true).clicked() {
                        self.settings.show_repositories = true;
                        self.settings.pin_repositories = true;
                        self.settings.forget_missing_recent();
                    }
                } else {
                    ui.add_space(6.0);
                }
                ui.menu_button(
                    RichText::new(format!("{} {}", snapshot.name, icon::CARET_DOWN)).strong().size(15.0).color(c.accent),
                    |ui| self.repository_menu(ui),
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                let idle = self.idle();
                let filter = &mut self.repos[self.active].branch_filter;
                ui.label(RichText::new(icon::MAGNIFYING_GLASS).color(c.muted));
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text(tr("Filter references"))
                        .frame(egui::Frame::NONE)
                        .desired_width((ui.available_width() - 34.0).max(40.0)),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter references")));
                if widgets::icon_button(ui, icon::PLUS, tr("New branch at HEAD"), idle && snapshot.head_hash.is_some()).clicked() {
                    self.dialog = Some(Dialog::input(
                        tr("New branch"),
                        tr("Create a branch at HEAD and switch to it"),
                        "",
                        InputKind::CreateBranch { branch: snapshot.current_branch.clone(), head: snapshot.head_hash.clone() },
                    ));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("sidebar").auto_shrink(false).show(ui, |ui| self.sidebar_sections(ui, &snapshot));
        });
    }

    fn sidebar_sections(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        let c = theme::of(ui);
        let idle = self.idle();
        let can_switch = idle && snapshot.operation.is_none();
        let filter = self.repo().map(|r| r.branch_filter.to_lowercase()).unwrap_or_default();
        let matches = |text: &str| filter.is_empty() || text.to_lowercase().contains(&filter);
        let other_worktrees = GitClient::branches_in_other_worktrees(snapshot);
        let hidden_refs = self.hidden_branches();
        let requests = self.shown_requests();

        // A branch that became current, was deleted, or is not listed any more leaves the selection.
        if let Some(repo) = self.repos.get_mut(self.active) {
            repo.selected_branches
                .retain(|selected| snapshot.branches.iter().any(|b| !b.is_remote && !b.is_current && b.name == selected.name));
        }
        // Escape clears the branch selection unless a dialog or the palette has the key.
        if self.dialog.is_none() && self.palette.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.clear_branch_selection();
        }
        let selected_ids: Vec<String> = self.repo().map(|r| r.selected_branches.iter().map(Branch::id).collect()).unwrap_or_default();

        let locals: Vec<Branch> = snapshot.branches.iter().filter(|b| !b.is_remote && matches(&b.name)).cloned().collect();
        let tracking = self.repos[self.active].branch_tracking.as_mut().and_then(|task| task.get()).cloned().flatten().unwrap_or_default();
        section(ui, "local", icon::LAPTOP, tr("Local"), locals.len(), true, |ui| {
            if locals.is_empty() {
                ui.label(RichText::new(tr("   No local branches")).small().color(c.muted));
            }
            for branch in &locals {
                if skipped_off_screen(ui) {
                    continue;
                }
                let in_other = other_worktrees.contains(&branch.name);
                let (glyph, color) = if branch.is_current { (icon::CHECK_CIRCLE, c.accent) } else { (icon::GIT_BRANCH, c.muted) };
                let mut text = RichText::new(branch.display_name());
                if branch.is_current {
                    text = text.strong().color(c.accent);
                }
                let trailing = if branch.is_current {
                    match (snapshot.ahead, snapshot.behind) {
                        (Some(a), Some(b)) if a + b > 0 => Some(RichText::new(format!("↑{a} ↓{b}")).small().monospace().color(c.muted)),
                        _ => None,
                    }
                } else if in_other {
                    Some(RichText::new(icon::FOLDERS).color(c.muted))
                } else {
                    // Other branches show how far they are from their upstreams too.
                    match tracking.get(&branch.name) {
                        Some(Tracking::Counts { ahead, behind }) => {
                            Some(RichText::new(format!("↑{ahead} ↓{behind}")).small().monospace().color(c.muted))
                        }
                        Some(Tracking::Gone) => Some(RichText::new(tr("gone")).small().color(c.warning)),
                        None => None,
                    }
                };
                let tracking_note = match tracking.get(&branch.name) {
                    Some(Tracking::Counts { ahead, behind }) if !branch.is_current => {
                        format!(
                            "\n{}",
                            tr_fmt!(
                                "{commits} to push, {behind} to pull",
                                commits = tr_count("{count} commit", "{count} commits", *ahead),
                                behind = behind
                            )
                        )
                    }
                    Some(Tracking::Gone) => format!("\n{}", tr("Its upstream branch no longer exists on the remote")),
                    _ => String::new(),
                };
                let hidden = hidden_refs.contains(&branch.full_ref());
                let marker = hidden.then(|| RichText::new(icon::EYE_SLASH).color(c.muted));
                let is_selected = selected_ids.contains(&branch.id());
                let check = branch_checks::check_for(requests.as_deref(), Some(branch));
                let dot_id = ui.make_persistent_id(("check", branch.id()));
                let (response, dot_response) =
                    row_with_dot(ui, glyph, color, text, trailing, marker, is_selected, check.as_ref().map(|check| (&check.dot, dot_id)));
                if let (Some(check), Some(dot_response)) = (&check, dot_response) {
                    if dot_response.clicked() {
                        self.open_request_checks(check.forge, check.request);
                    }
                }
                let stacked = self.stack_parent_of(&branch.name).map(|parent| format!("\n\u{21b3} {parent}")).unwrap_or_default();
                let response = response.on_hover_text(format!(
                    "{}  {}{}{tracking_note}{}{stacked}",
                    short(&branch.tip),
                    branch.subject,
                    if in_other { format!("\n{}", tr("Checked out in another worktree")) } else { String::new() },
                    if hidden { format!("\n{}", tr("Hidden from the graph")) } else { String::new() }
                ));
                // Drag a branch onto the current branch to merge it in or rebase onto it.
                if !branch.is_current {
                    response.dnd_set_drag_payload(branch.clone());
                } else if response.dnd_hover_payload::<Branch>().is_some() {
                    if let Some(source) = response.dnd_release_payload::<Branch>() {
                        if can_switch {
                            self.dialog = Some(Dialog::Integrate { source: (*source).clone() });
                        }
                    }
                }
                // Commits dragged from the graph are cherry-picked onto this branch. A branch checked
                // out in another worktree cannot take them here.
                if !in_other && response.dnd_hover_payload::<DraggedCommits>().is_some() {
                    history::drop_outline(ui, response.rect);
                    if let Some(commits) = response.dnd_release_payload::<DraggedCommits>() {
                        self.drop_commits_on_branch(commits.0.clone(), branch.clone());
                    }
                }
                if response.double_clicked() && !branch.is_current && can_switch && !in_other {
                    self.checkout(branch.clone());
                }
                if response.clicked() {
                    // Command-click (Ctrl-click elsewhere) chooses branches for deleting together; a plain click clears them.
                    if ui.input(|i| i.modifiers.command) {
                        self.toggle_branch_selection(branch);
                    } else {
                        self.clear_branch_selection();
                        self.select_commit(branch.tip.clone());
                    }
                }
                response.context_menu(|ui| self.branch_menu(ui, branch, snapshot, can_switch && !in_other));
            }
        });

        let remote_count = snapshot.branches.iter().filter(|b| b.is_remote).count();
        section(ui, "remote", icon::GLOBE, tr("Remote"), remote_count, true, |ui| {
            if snapshot.remotes.is_empty() && section_link(ui, icon::PLUS, tr("Add a remote…")).clicked() {
                self.open_tool(Box::new(tools::repository_settings::RepositorySettingsWindow::new()));
            }
            for remote in &snapshot.remotes {
                let id = ui.make_persistent_id(("remote", remote));
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, !filter.is_empty());
                // A filter reveals the remote's matching branches even if it was collapsed.
                if !filter.is_empty() {
                    state.set_open(true);
                }
                let (_, header, _) = state
                    .show_header(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{}  {remote}", icon::CLOUD)).strong()).sense(egui::Sense::click()))
                    })
                    .body_unindented(|ui| {
                        for branch in snapshot.branches.iter().filter(|b| b.remote_name(&snapshot.remotes) == Some(remote.as_str())) {
                            let display = branch.display_name();
                            let name = display.strip_prefix(&format!("{remote}/")).unwrap_or(&display).to_string();
                            if !matches(&display) || skipped_off_screen(ui) {
                                continue;
                            }
                            let hidden = hidden_refs.contains(&branch.full_ref());
                            let marker = hidden.then(|| RichText::new(icon::EYE_SLASH).color(c.muted));
                            let check = branch_checks::check_for(requests.as_deref(), Some(branch));
                            let dot_id = ui.make_persistent_id(("check", branch.id()));
                            let (response, dot_response) = row_with_dot(
                                ui,
                                icon::GIT_BRANCH,
                                c.remote_branch,
                                RichText::new(name),
                                None,
                                marker,
                                false,
                                check.as_ref().map(|check| (&check.dot, dot_id)),
                            );
                            if let (Some(check), Some(dot_response)) = (&check, dot_response) {
                                if dot_response.clicked() {
                                    self.open_request_checks(check.forge, check.request);
                                }
                            }
                            let response = response.on_hover_text(format!(
                                "{}  {}{}",
                                short(&branch.tip),
                                branch.subject,
                                if hidden { format!("\n{}", tr("Hidden from the graph")) } else { String::new() }
                            ));
                            response.dnd_set_drag_payload(branch.clone());
                            if response.double_clicked() && can_switch {
                                self.checkout(branch.clone());
                            }
                            if response.clicked() {
                                self.clear_branch_selection();
                                self.select_commit(branch.tip.clone());
                            }
                            response.context_menu(|ui| self.branch_menu(ui, branch, snapshot, can_switch));
                        }
                    });
                header.inner.context_menu(|ui| self.remote_menu(ui, remote, snapshot));
            }
        });

        let worktrees: Vec<&nicegit_core::Worktree> =
            snapshot.worktrees.iter().filter(|w| matches(&w.path) || w.branch.as_deref().is_some_and(matches)).collect();
        {
            let head = snapshot.head_hash.clone();
            let new_from_head = section_with_action(
                ui,
                "worktrees",
                icon::FOLDERS,
                tr("Worktrees"),
                worktrees.len(),
                true,
                Some((icon::PLUS, tr("New worktree…"), idle && head.is_some())),
                |ui| {
                    for worktree in worktrees {
                        self.worktree_row(ui, worktree, snapshot, idle);
                    }
                },
            );
            if let (true, Some(head)) = (new_from_head, head) {
                self.open_tool(Box::new(tools::worktrees::WorktreesWindow::for_new_branch(head, "HEAD".into())));
            }
        }

        let tags: Vec<&String> = snapshot.tags.iter().filter(|t| matches(t)).collect();
        section(ui, "tags", icon::TAG, tr("Tags"), tags.len(), false, |ui| {
            if tags.is_empty() {
                ui.label(RichText::new(tr("   No tags")).small().color(c.muted));
            }
            for tag in tags {
                let tip = snapshot.tag_tips.get(tag).cloned().unwrap_or_default();
                let response = row(ui, icon::TAG, c.tag, RichText::new(tag), None, None, false);
                // A tag's details are read the first time its row is hovered, not for every tag up front.
                let response = if response.hovered() {
                    let text = self.tag_hover_text(tag, &tip);
                    response.on_hover_text(text)
                } else {
                    response
                };
                if response.clicked() {
                    if let Some(commit) = self.tag_commit(tag) {
                        self.select_commit(commit);
                    }
                }
                response.context_menu(|ui| self.tag_menu(ui, tag, &tip, snapshot));
            }
            // Pushes every local tag a remote lacks, after the list of those tags is read and shown.
            let idle = self.idle();
            for remote in &snapshot.remotes {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    if ui
                        .add_enabled(
                            idle,
                            egui::Button::new(format!("{}  {}", icon::ARROW_LINE_UP, tr_fmt!("Push tags to {remote}…", remote = remote)))
                                .small(),
                        )
                        .clicked()
                    {
                        self.scan_tags_for_remote(remote.clone(), snapshot.remote_push_addresses.clone());
                    }
                });
            }
        });

        // Creating a branch from a stash rewrites working files, so the unsaved editor blocks it too.
        let editor_open = self.has_unsaved_editor();
        section(ui, "stashes", icon::ARCHIVE, tr("Stashes"), snapshot.stashes.len(), true, |ui| {
            if snapshot.stashes.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.label(RichText::new(tr("No stashes")).small().color(c.muted));
                });
            }
            if section_link(ui, icon::SLIDERS_HORIZONTAL, tr("Manage stashes…")).clicked() {
                self.open_tool(Box::new(tools::stash::StashWindow::new()));
            }
            for stash in &snapshot.stashes {
                let selected = matches!(self.repo().map(|r| &r.selection), Some(Selection::Stash { hash, .. }) if *hash == stash.hash);
                let response = row(ui, icon::ARCHIVE_BOX, c.muted, RichText::new(&stash.message), None, None, selected)
                    .on_hover_text(&stash.reference);
                if response.clicked() {
                    self.select_stash(stash.clone());
                }
                response.context_menu(|ui| {
                    let allowed = idle && snapshot.operation.is_none();
                    if ui.add_enabled(allowed, egui::Button::new(format!("{}  {}", icon::TRAY_ARROW_DOWN, tr("Apply")))).clicked() {
                        ui.close();
                        let stash = stash.clone();
                        // The label names the stash, so a refusal can offer to apply it into the changes.
                        self.act(
                            &tr_fmt!("Apply {stash}", stash = stash.reference),
                            self.guard_rewrite(move |client, path| {
                                client.apply_stash(&stash, path).map(|_| Some(tr("Applied the stash.").into()))
                            }),
                        );
                    }
                    if ui
                        .add_enabled(allowed, egui::Button::new(format!("{}  {}", icon::TRAY_ARROW_UP, tr("Pop (apply and delete)"))))
                        .clicked()
                    {
                        ui.close();
                        let stash = stash.clone();
                        self.confirm(
                            tr_fmt!("Pop {stash}?", stash = stash.reference),
                            tr_fmt!(
                                "“{message}” is applied to your working files and then deleted. If applying fails, the stash is kept.",
                                message = stash.message
                            ),
                            tr("Pop"),
                            Pending::PopStash(stash),
                        );
                    }
                    if ui
                        .add_enabled(
                            allowed && !editor_open,
                            egui::Button::new(format!("{}  {}", icon::GIT_BRANCH, tr("Create branch from stash…"))),
                        )
                        .clicked()
                    {
                        ui.close();
                        self.dialog = Some(Dialog::input(
                            tr("Branch from stash"),
                            tr("Branch name"),
                            "",
                            InputKind::BranchFromStash {
                                stash: stash.clone(),
                                branch: snapshot.current_branch.clone(),
                                head: snapshot.head_hash.clone(),
                            },
                        ));
                    }
                    if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Rename…")))).clicked() {
                        ui.close();
                        self.dialog = Some(Dialog::input(
                            &tr_fmt!("Rename {stash}", stash = stash.reference),
                            tr("New name"),
                            &stash.message,
                            InputKind::RenameStash(stash.clone()),
                        ));
                    }
                    ui.separator();
                    if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Delete…")))).clicked() {
                        ui.close();
                        self.confirm(
                            tr_fmt!("Delete {stash}?", stash = stash.reference),
                            tr_fmt!("“{message}” will be deleted.", message = stash.message),
                            tr("Delete"),
                            Pending::DropStash(stash.clone()),
                        );
                    }
                });
            }
        });

        let submodules =
            self.repos.get_mut(self.active).and_then(|r| r.submodules.as_mut()).and_then(|t| t.get().cloned()).unwrap_or_default();
        if !submodules.is_empty() {
            section(ui, "submodules", icon::PACKAGE, tr("Submodules"), submodules.len(), false, |ui| {
                use nicegit_core::submodule::SubmoduleState;
                if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::ARROWS_CLOCKWISE, tr("Update all"))).small()).clicked() {
                    self.act(tr("Update all submodules"), |client, repo| {
                        client.update_submodules(repo).map(|_| Some(tr("Checked out every submodule at its recorded commit.").to_string()))
                    });
                }
                for submodule in &submodules {
                    let (state, color) = match &submodule.state {
                        SubmoduleState::NotCheckedOut => (tr("not checked out").to_string(), c.muted),
                        SubmoduleState::AtRecordedCommit => (tr("at recorded commit").to_string(), c.added),
                        SubmoduleState::OnAnotherCommit(commit) => (tr_fmt!("on {commit}", commit = short(commit)), c.warning),
                    };
                    let state = if submodule.has_local_changes { tr_fmt!("{state} · changed", state = state) } else { state };
                    let response = row(
                        ui,
                        icon::PACKAGE,
                        color,
                        RichText::new(&submodule.path),
                        Some(RichText::new(state).small().color(color)),
                        None,
                        false,
                    )
                    .on_hover_text(tr_fmt!("Recorded commit {commit}", commit = short(&submodule.recorded_commit)));
                    let checked_out = submodule.state != SubmoduleState::NotCheckedOut;
                    let repo_path = self.repo().map(|r| r.path.clone()).unwrap_or_default();
                    let folder = submodule.path.split('/').fold(repo_path, |path, part| path.join(part));
                    if response.double_clicked() && checked_out {
                        self.open(folder.clone());
                    }
                    response.context_menu(|ui| {
                        if ui.add_enabled(checked_out, egui::Button::new(format!("{}  {}", icon::FOLDER_OPEN, tr("Open")))).clicked() {
                            ui.close();
                            self.open(folder.clone());
                        }
                        let label = if checked_out { tr("Check out recorded commit") } else { tr("Initialise and check out") };
                        if ui.add_enabled(idle, egui::Button::new(format!("{}  {label}", icon::ARROW_COUNTER_CLOCKWISE))).clicked() {
                            ui.close();
                            let path = submodule.path.clone();
                            self.act(tr("Update submodule"), move |client, repo| {
                                client
                                    .update_submodule(&path, repo)
                                    .map(|_| Some(tr_fmt!("Checked out {path} at its recorded commit.", path = path)))
                            });
                        }
                        if ui.button(format!("{}  {}", icon::FOLDER, tr("Show in file manager"))).clicked() {
                            ui.close();
                            crate::ui::changes::reveal(&folder);
                        }
                    });
                }
            });
        }

        // Pull requests and issues load on demand from a chosen github.com remote.
        self.github_section(ui, snapshot, nicegit_core::github::ItemKind::PullRequest);
        self.github_section(ui, snapshot, nicegit_core::github::ItemKind::Issue);
    }

    /// The commit a tag points to, from the loaded history's decorations.
    /// One worktree in the sidebar's Worktrees section: its branch or detached HEAD, its status from the
    /// last read, and the actions its menu offers. The main worktree cannot be locked or removed.
    fn worktree_row(&mut self, ui: &mut Ui, worktree: &nicegit_core::Worktree, snapshot: &Snapshot, idle: bool) {
        let c = theme::of(ui);
        let current = worktree.path == snapshot.root_path;
        let main = snapshot.worktrees.first().is_some_and(|first| first.path == worktree.path);
        let summary = self.worktree_summary(&worktree.path).cloned();
        let changed = summary.as_ref().map_or(0, |s| s.changed_paths);
        let label = match (worktree.branch.as_ref(), worktree.head.as_deref()) {
            (Some(branch), _) if !worktree.is_detached => branch.clone(),
            (_, Some(head)) => tr_fmt!("{hash} (detached)", hash = short(head)),
            _ => tr("Detached HEAD").into(),
        };
        let mut marks = Vec::new();
        if changed > 0 {
            marks.push(format!("{} {changed}", icon::PENCIL_SIMPLE));
        }
        if worktree.is_locked {
            marks.push(icon::LOCK.to_string());
        }
        let trailing = if worktree.is_prunable {
            Some(RichText::new(tr("missing")).small().color(c.warning))
        } else {
            (!marks.is_empty()).then(|| RichText::new(marks.join("  ")).small().color(if changed > 0 { c.warning } else { c.muted }))
        };
        let glyph = if current {
            icon::FOLDER_OPEN
        } else if worktree.agent().is_some() {
            icon::ROBOT
        } else {
            icon::FOLDER
        };
        let mut hover = vec![worktree.path.clone()];
        if let Some(agent) = worktree.agent() {
            hover.push(tr_fmt!("Agent: {name}", name = agent));
        }
        if let Some(summary) = &summary {
            if let Some(subject) = &summary.subject {
                hover.push(subject.clone());
            }
            hover.push(if summary.changed_paths == 0 {
                tr("Clean").into()
            } else {
                tools::worktrees::status_words(summary).into_iter().map(|(word, _)| word).collect::<Vec<_>>().join(", ")
            });
        }
        if worktree.is_locked {
            hover.push(match &worktree.lock_reason {
                Some(reason) => tr_fmt!("Locked: {reason}", reason = reason),
                None => tr("Locked").into(),
            });
        }
        let response = row(ui, glyph, if current { c.accent } else { c.muted }, RichText::new(label), trailing, None, current)
            .on_hover_text(hover.join("\n"));
        if response.clicked() && !current && idle && !worktree.is_prunable {
            self.open(PathBuf::from(&worktree.path));
        }
        let path = worktree.path.clone();
        response.context_menu(|ui| {
            if ui
                .add_enabled(!current && !worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::FOLDER_OPEN, tr("Open"))))
                .clicked()
            {
                ui.close();
                self.open(PathBuf::from(&worktree.path));
            }
            if ui.button(format!("{}  {}", icon::COPY, tr("Copy path"))).clicked() {
                ui.close();
                ui.ctx().copy_text(worktree.path.clone());
            }
            if ui
                .add_enabled(!worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::FOLDER, tr("Show in file manager"))))
                .clicked()
            {
                ui.close();
                crate::ui::changes::reveal(std::path::Path::new(&worktree.path));
            }
            if worktree.is_locked {
                if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::LOCK_OPEN, tr("Unlock")))).clicked() {
                    ui.close();
                    let path = path.clone();
                    self.act(tr("Unlock the worktree"), move |client, dir| {
                        client.unlock_worktree(&path, dir).map(|_| Some(tr("Unlocked the worktree.").into()))
                    });
                }
            } else if ui
                .add_enabled(idle && !main && !worktree.is_prunable, egui::Button::new(format!("{}  {}", icon::LOCK, tr("Lock"))))
                .clicked()
            {
                ui.close();
                let path = path.clone();
                self.act(tr("Lock the worktree"), move |client, dir| {
                    client.lock_worktree(&path, "", dir).map(|_| Some(tr("Locked the worktree.").into()))
                });
            }
            if ui
                .add_enabled(
                    idle && !main && !current && !worktree.is_prunable && !worktree.is_locked,
                    egui::Button::new(format!("{}  {}", icon::TRASH, tr("Remove…"))),
                )
                .clicked()
            {
                ui.close();
                self.open_tool(Box::new(tools::worktrees::WorktreesWindow::confirming_removal(path.clone())));
            }
            if ui.button(format!("{}  {}", icon::GEAR, tr("Manage worktrees…"))).clicked() {
                ui.close();
                self.open_tool(Box::new(tools::worktrees::WorktreesWindow::new()));
            }
        });
    }

    fn tag_commit(&self, tag: &str) -> Option<String> {
        let decoration = format!("tag: {tag}");
        self.snapshot()?.commits.iter().find(|c| c.refs.contains(&decoration)).map(|c| c.hash.clone())
    }

    /// The hover text of a tag row. Its details are read in the background, and read again only
    /// when the tag's tip has moved since they were read.
    fn tag_hover_text(&mut self, tag: &str, tip: &str) -> String {
        let context = self.worker.context.clone();
        let Some(repo) = self.repo_mut() else { return tag.to_string() };
        if repo.tag_details.get(tag).is_none_or(|(read_tip, _)| read_tip != tip) {
            let (name, path) = (tag.to_string(), repo.path.clone());
            let task = Task::spawn(&context, move || {
                let client = GitClient::new();
                let details = client.tag_details(&name, &path)?;
                // The message of a signed tag ends with "(signed)", so only such a tag is checked.
                let signature = match &details {
                    Some(details) if details.message.ends_with("(signed)") => client.tag_signature(&name, &path)?,
                    _ => None,
                };
                Ok((details, signature))
            });
            repo.tag_details.insert(tag.to_string(), (tip.to_string(), task));
        }
        let Some((_, task)) = repo.tag_details.get_mut(tag) else { return tag.to_string() };
        match task.get() {
            None => format!("{tag}\n{}", tr("Loading…")),
            Some(Err(error)) => format!("{tag}\n{}", tr_fmt!("Could not read this tag: {error}", error = error)),
            Some(Ok((None, _))) => format!("{tag}\n{}", tr_fmt!("Lightweight tag at {commit}", commit = short(tip))),
            Some(Ok((Some(details), signature))) => {
                let mut text = annotated_tag_text(tag, details);
                if let Some(signature) = signature {
                    text.push('\n');
                    text.push_str(&tag_signature_text(signature));
                }
                text
            }
        }
    }

    fn tag_menu(&mut self, ui: &mut Ui, tag: &str, tip: &str, snapshot: &Snapshot) {
        let idle = self.idle();
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy name"))).clicked() {
            ui.close();
            ui.ctx().copy_text(tag.to_string());
        }
        for remote in &snapshot.remotes {
            if ui
                .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::ARROW_LINE_UP, tr_fmt!("Push to {remote}", remote = remote))))
                .clicked()
            {
                ui.close();
                let (tag, tip, remote, addresses) =
                    (tag.to_string(), tip.to_string(), remote.clone(), snapshot.remote_push_addresses.clone());
                self.act(tr("Push tag"), move |client, path| {
                    client
                        .push_tag(&tag, &remote, &tip, addresses.get(&remote).map(Vec::as_slice).unwrap_or_default(), path)
                        .map(|_| Some(tr_fmt!("Pushed {tag} to {remote}.", tag = tag, remote = remote)))
                });
            }
            if ui
                .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::CLOUD_X, tr_fmt!("Delete from {remote}…", remote = remote))))
                .clicked()
            {
                ui.close();
                let (tag, tip, remote, addresses) =
                    (tag.to_string(), tip.to_string(), remote.clone(), snapshot.remote_push_addresses.clone());
                self.confirm(
                    tr_fmt!("Delete {tag} from {remote}?", tag = tag, remote = remote),
                    tr_fmt!("The tag is removed from {remote} for everyone who uses it, while it still matches your local tag. Your local tag is kept.", remote = remote),
                    tr("Delete from remote"),
                    Pending::DeleteRemoteTag { tag, tip, remote, addresses },
                );
            }
        }
        ui.separator();
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Delete local tag…")))).clicked() {
            ui.close();
            self.confirm(
                tr_fmt!("Delete tag {tag}?", tag = tag),
                tr("The tag is removed from this repository only, not from remotes."),
                tr("Delete"),
                Pending::DeleteTag { name: tag.to_string(), tip: tip.to_string() },
            );
        }
    }

    /// A remote's menu: a fetch of that remote alone, its first fetch address, and its settings.
    fn remote_menu(&mut self, ui: &mut Ui, remote: &str, snapshot: &Snapshot) {
        let idle = self.idle();
        if ui
            .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::CLOUD_ARROW_DOWN, tr_fmt!("Fetch {remote}", remote = remote))))
            .clicked()
        {
            ui.close();
            self.fetch_remote(remote.to_string());
        }
        // Every local branch to the same name, after a confirmation that lists them.
        let has_local_branches = snapshot.branches.iter().any(|branch| !branch.is_remote && !branch.is_detached());
        if ui
            .add_enabled(
                idle && has_local_branches,
                egui::Button::new(format!("{}  {}", icon::ARROW_LINE_UP, tr_fmt!("Push all branches to {remote}…", remote = remote))),
            )
            .clicked()
        {
            ui.close();
            self.open_push_branches(remote.to_string());
        }
        if let Some(address) = snapshot.remote_fetch_addresses.get(remote).and_then(|addresses| addresses.first()) {
            if ui.button(format!("{}  {}", icon::COPY, tr("Copy fetch URL"))).clicked() {
                ui.close();
                ui.ctx().copy_text(address.clone());
            }
        }
        // The repository's pages, from the remote's address only when it is on a supported host.
        if let Some(repository) = crate::git_ext::hosted_repository_for_remote(snapshot, remote, self.settings.listed_hosts()) {
            ui.menu_button(format!("{}  {}", icon::ARROW_SQUARE_OUT, tr_fmt!("Open on {host}", host = repository.kind.name())), |ui| {
                let mut pages = vec![
                    (crate::git_ext::host_glyph(repository.kind), tr("Repository"), repository.home_url()),
                    (icon::GIT_PULL_REQUEST, crate::git_ext::pull_request_label(repository.kind), repository.pull_requests_url()),
                ];
                // Issues and Actions are GitHub pages; the other hosts' pages are not listed here.
                if let Some(url) = repository.github_page_url(tr("issues")) {
                    pages.push((icon::CIRCLE_DASHED, tr("Issues"), url));
                }
                if let Some(url) = repository.github_page_url("actions") {
                    pages.push((icon::PLAY, tr("Actions"), url));
                }
                for (glyph, label, url) in pages {
                    if ui.button(format!("{glyph}  {label}")).on_hover_text(&url).clicked() {
                        ui.close();
                        crate::ui::changes::open_url(&url);
                    }
                }
            });
        }
        ui.separator();
        if ui.button(format!("{}  {}", icon::GEAR, tr("Edit in Repository Settings…"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::repository_settings::RepositorySettingsWindow::on_remotes()));
        }
    }

    /// Adds or removes a local branch from the deletion selection. The current branch cannot be chosen.
    fn toggle_branch_selection(&mut self, branch: &Branch) {
        if branch.is_current {
            self.notify(tr("The current branch cannot be selected for deletion."), false);
            return;
        }
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        match repo.selected_branches.iter().position(|selected| selected.id() == branch.id()) {
            Some(index) => {
                repo.selected_branches.remove(index);
            }
            None => repo.selected_branches.push(branch.clone()),
        }
    }

    fn clear_branch_selection(&mut self) {
        if let Some(repo) = self.repos.get_mut(self.active) {
            repo.selected_branches.clear();
        }
    }

    /// The selected branches with whether each is unmerged into the current branch, as the snapshot
    /// shows them now. The tip kept is the one shown when the branch was selected, so a moved branch is
    /// refused when the deletion runs.
    fn deletable_selection(&self, snapshot: &Snapshot) -> Vec<(Branch, bool)> {
        let Some(repo) = self.repo() else { return Vec::new() };
        repo.selected_branches
            .iter()
            .filter_map(|selected| {
                let listed = snapshot.branches.iter().find(|b| !b.is_remote && !b.is_current && b.name == selected.name)?;
                Some((selected.clone(), !Self::branch_is_merged(listed, snapshot)))
            })
            .collect()
    }

    /// Confirms deleting every selected branch. Each is named, unmerged ones are called out, and Undo is
    /// explained.
    fn request_delete_selected_branches(&mut self, snapshot: &Snapshot) {
        let branches = self.deletable_selection(snapshot);
        if branches.is_empty() {
            return;
        }
        let names = |list: Vec<&str>| {
            let shown = list.iter().take(15).copied().collect::<Vec<_>>().join(", ");
            match list.len().saturating_sub(15) {
                0 => shown,
                more => tr_fmt!("{shown}, and {more} more", shown = shown, more = more),
            }
        };
        let all: Vec<&str> = branches.iter().map(|(branch, _)| branch.name.as_str()).collect();
        let unmerged: Vec<&str> = branches.iter().filter(|(_, unmerged)| *unmerged).map(|(branch, _)| branch.name.as_str()).collect();
        let mut message = tr_fmt!("Deletes {names}.", names = names(all));
        if !unmerged.is_empty() {
            message.push_str(&tr_fmt!(" Not merged into {branch}: {names}. Those hold commits found on no other branch, so they are deleted only while each still points to the tip shown.", branch = snapshot.current_branch, names = names(unmerged)));
        }
        message.push_str(tr(" Undo restores them at their tips until you take another undoable action."));
        let count = branches.len();
        self.confirm(
            tr_fmt!("Delete {count} branches?", count = count),
            message,
            tr("Delete branches"),
            Pending::DeleteBranches { branches },
        );
    }

    pub fn branch_menu(&mut self, ui: &mut Ui, branch: &Branch, snapshot: &Snapshot, can_switch: bool) {
        if ui.button(tr("Ask AI")).clicked() {
            self.ask_about(format!("{} {}", branch.full_ref(), branch.tip));
            ui.close();
        }
        let idle = self.idle();
        // Why an item is greyed out: a running action, then an unfinished merge or similar, then
        // the item's own reason.
        let why = |own: &str| -> String {
            if !idle {
                tr("Wait for the current action to finish").to_string()
            } else if let Some(operation) = snapshot.operation {
                tr_fmt!("Finish or abort the {operation} first", operation = operation.name())
            } else {
                own.to_string()
            }
        };
        let current = snapshot.current_branch.clone();
        // With two or more branches selected, the menu of one of them deletes the whole selection.
        let deletable = if branch.is_remote { Vec::new() } else { self.deletable_selection(snapshot) };
        let multi_delete = deletable.len() >= 2 && deletable.iter().any(|(selected, _)| selected.name == branch.name);
        if !branch.is_current
            && ui
                .add_enabled(can_switch, egui::Button::new(format!("{}  {}", icon::CHECK, tr("Check out"))))
                .on_disabled_hover_text(why(""))
                .clicked()
        {
            ui.close();
            self.checkout(branch.clone());
        }
        if !snapshot.remotes.is_empty()
            && ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::CLOUD_ARROW_DOWN, tr("Fetch")))).clicked()
        {
            ui.close();
            self.fetch();
        }
        if let Some(target) = crate::git_ext::pull_request_target(snapshot, branch, self.settings.listed_hosts()) {
            let button = ui.button(format!("{}  {}", icon::GIT_PULL_REQUEST, target.repository.create_label())).on_hover_text(tr_fmt!(
                "Create the {noun} through the {tool}",
                noun = target.repository.request_noun(),
                tool = target.repository.cli_name()
            ));
            if button.clicked() {
                ui.close();
                let context = ui.ctx().clone();
                self.open_pull_request(&context, branch);
            }
        }
        if let Some(link) = crate::git_ext::hosted_branch_link(snapshot, branch, self.settings.listed_hosts()) {
            let text = format!("{}  {}", icon::ARROW_SQUARE_OUT, tr_fmt!("Open branch on {host}", host = link.host.name()));
            if ui.button(text).on_hover_text(&link.url).clicked() {
                ui.close();
                crate::ui::changes::open_url(&link.url);
            }
        }
        if branch.is_current {
            if ui
                .add_enabled(
                    idle && snapshot.operation.is_none() && snapshot.upstream.is_some(),
                    egui::Button::new(format!("{}  {}", icon::ARROW_LINE_DOWN, tr("Pull"))),
                )
                .on_disabled_hover_text(why(tr("This branch has no upstream to pull from. Publish it first.")))
                .clicked()
            {
                ui.close();
                self.pull();
            }
            if ui
                .add_enabled(idle && !snapshot.remotes.is_empty(), egui::Button::new(format!("{}  {}", icon::ARROW_LINE_UP, tr("Push"))))
                .on_disabled_hover_text(if idle { tr("Add a remote to push to") } else { tr("Wait for the current action to finish") })
                .clicked()
            {
                ui.close();
                self.push();
            }
            let can_force_push = idle && snapshot.is_on_branch() && snapshot.operation.is_none() && snapshot.upstream.is_some();
            let force_push = ui
                .add_enabled(can_force_push, egui::Button::new(format!("{}  {}", icon::WARNING, tr("Force push…"))))
                .on_hover_text(tr("Replaces the remote branch with yours, if no one else has pushed since you last fetched"))
                .on_disabled_hover_text(why(tr("This branch has no upstream to replace. Publish it first.")));
            if force_push.clicked() {
                ui.close();
                self.request_force_push();
            }
        }
        if !branch.is_remote && !branch.is_detached() {
            for remote in &snapshot.remotes {
                if ui
                    .add_enabled(
                        idle,
                        egui::Button::new(format!(
                            "{}  {}",
                            icon::UPLOAD_SIMPLE,
                            tr_fmt!("Push to {remote}/{name}…", remote = remote, name = branch.name)
                        )),
                    )
                    .clicked()
                {
                    ui.close();
                    self.confirm(
                        tr_fmt!("Push {branch} to {remote}?", branch = branch.name, remote = remote),
                        tr_fmt!(
                            "Updates {remote}/{name} to {tip} ({subject}). Only this branch is pushed; tags are not.",
                            remote = remote,
                            name = branch.name,
                            tip = short(&branch.tip),
                            subject = branch.subject
                        ),
                        tr("Push"),
                        Pending::PushBranch {
                            branch: branch.clone(),
                            remote: remote.clone(),
                            addresses: snapshot.remote_push_addresses.clone(),
                        },
                    );
                }
            }
        }
        if !branch.is_remote {
            if let Some(stack) = self.stack_of(&branch.name).filter(|stack| stack.branches.len() >= 2) {
                let names: Vec<String> = stack.branches.iter().map(|member| member.name.clone()).collect();
                let count = names.len();
                let label = tr_fmt!("Push stack ({count} branches)…", count = count);
                let can_push = idle && snapshot.operation.is_none();
                if ui.add_enabled(can_push, egui::Button::new(format!("{}  {}", icon::STACK, label))).clicked() {
                    ui.close();
                    self.request_push_stack(names);
                }
            }
            if branch.is_current {
                let outdated = self.outdated_for(&branch.name);
                let label = tr_fmt!("Restack branches on {name}…", name = branch.name);
                let can_restack = idle && outdated.is_some() && snapshot.operation.is_none();
                if ui.add_enabled(can_restack, egui::Button::new(format!("{}  {}", icon::GIT_BRANCH, label))).clicked() {
                    ui.close();
                    if let Some(outdated) = outdated {
                        self.request_restack(outdated);
                    }
                }
            }
        }
        if !branch.is_current && snapshot.is_on_branch() {
            if ui
                .add_enabled(
                    can_switch,
                    egui::Button::new(format!("{}  {}", icon::GIT_MERGE, tr_fmt!("Merge into {current}…", current = current))),
                )
                .clicked()
            {
                ui.close();
                self.request_merge(branch.clone());
            }
            if ui
                .add_enabled(
                    can_switch,
                    egui::Button::new(format!("{}  {}", icon::GIT_PULL_REQUEST, tr_fmt!("Rebase {current} onto this…", current = current))),
                )
                .clicked()
            {
                ui.close();
                self.request_rebase(branch.clone());
            }
        }
        // Reset the current branch to this one, or, on the current branch's own label, to its
        // upstream. Each mode opens the reset window with that mode chosen, so it still confirms.
        if snapshot.is_on_branch() {
            let target = if branch.is_current { self.upstream_branch() } else { Some(branch.clone()) };
            if let Some(target) = target {
                self.reset_menu(ui, &target, &current, snapshot, idle && snapshot.operation.is_none());
            }
        }
        if !branch.is_current
            && snapshot.head_hash.is_some()
            && ui.button(format!("{}  {}", icon::GIT_DIFF, tr_fmt!("Compare with {current}…", current = current))).clicked()
        {
            ui.close();
            let other = branch.display_name();
            self.open_tool(Box::new(tools::branch_compare::BranchCompareWindow::new(other, branch.tip.clone(), current.clone())));
        }
        if !branch.is_remote
            && !branch.is_detached()
            && ui.button(format!("{}  {}", icon::GIT_DIFF, tr("Compare with previous version…"))).clicked()
        {
            ui.close();
            let start = tools::range_diff::Start::Branch(branch.name.clone());
            self.open_tool(Box::new(tools::range_diff::RangeDiffWindow::new(start)));
        }
        if !branch.is_detached() && ui.button(format!("{}  {}", icon::CLOCK_COUNTER_CLOCKWISE, tr("Tip history…"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::reflog::ReflogWindow::for_branch(branch)));
        }
        ui.separator();
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::GIT_BRANCH, tr("Create branch here…")))).clicked() {
            ui.close();
            self.dialog = Some(Dialog::input(
                tr("New branch"),
                &tr_fmt!("Create a branch at {branch}", branch = branch.display_name()),
                "",
                InputKind::CreateBranchFrom(branch.clone()),
            ));
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TAG, tr("Create tag here…")))).clicked() {
            ui.close();
            self.dialog = Some(Dialog::new_tag(branch.tip.clone(), snapshot));
        }
        // Git lists remote HEAD aliases with a symbolic ref, and the branch listing leaves them out,
        // so every remote-tracking branch here is a real branch on its remote.
        if let Some(remote) = branch.remote_name(&snapshot.remotes) {
            let display = branch.display_name();
            let name = display.strip_prefix(&format!("{remote}/")).unwrap_or(&display).to_string();
            ui.separator();
            if ui
                .add_enabled(idle, egui::Button::new(format!("{}  {}", icon::CLOUD_X, tr_fmt!("Delete {display}…", display = display))))
                .clicked()
            {
                ui.close();
                let tracking_ref = format!("refs/{}", branch.name);
                let trackers: Vec<&str> = snapshot
                    .branches
                    .iter()
                    .filter(|local| !local.is_remote && local.upstream.as_deref() == Some(tracking_ref.as_str()))
                    .map(|local| local.name.as_str())
                    .collect();
                let mut message = tr_fmt!("The branch is removed from {remote} for everyone who uses it, while it still points to {tip}. Local branches are not changed.", remote = remote, tip = short(&branch.tip));
                match trackers.as_slice() {
                    [] => {}
                    [only] => message.push_str(&tr_fmt!(" {branch} tracks it; its upstream will be gone.", branch = only)),
                    many => message.push_str(&tr_fmt!(" {branches} track it; their upstreams will be gone.", branches = many.join(", "))),
                }
                self.confirm(
                    tr_fmt!("Delete {display}?", display = display),
                    message,
                    tr("Delete from remote"),
                    Pending::DeleteRemoteBranch {
                        remote: remote.to_string(),
                        branch: name,
                        tip: branch.tip.clone(),
                        addresses: snapshot.remote_push_addresses.clone(),
                    },
                );
            }
        }
        // A local branch checked out in another worktree opens that worktree, since Git refuses a second checkout.
        let other_worktree = (!branch.is_remote)
            .then(|| {
                snapshot
                    .worktrees
                    .iter()
                    .find(|w| w.branch.as_deref() == Some(branch.name.as_str()) && !w.is_detached && w.path != snapshot.root_path)
            })
            .flatten();
        if let Some(other) = other_worktree {
            if ui
                .add_enabled(idle && !other.is_prunable, egui::Button::new(format!("{}  {}", icon::FOLDERS, tr("Open its worktree"))))
                .clicked()
            {
                ui.close();
                self.open(PathBuf::from(&other.path));
            }
        }
        if !branch.is_detached()
            && ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::FOLDERS, tr("New worktree from here…")))).clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::worktrees::WorktreesWindow::for_new_branch(branch.tip.clone(), branch.display_name())));
        }
        if !branch.is_remote && !branch.is_detached() {
            if other_worktree.is_none()
                && !branch.is_current
                && ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::FOLDERS, tr("Create worktree…")))).clicked()
            {
                ui.close();
                self.open_tool(Box::new(tools::worktrees::WorktreesWindow::for_branch(branch.name.clone(), branch.tip.clone())));
            }
            let remotes = snapshot.remotes.clone();
            if !remotes.is_empty() {
                ui.menu_button(format!("{}  {}", icon::ARROWS_LEFT_RIGHT, tr("Upstream")), |ui| {
                    for remote_branch in snapshot.branches.iter().filter(|b| b.is_remote) {
                        let name = remote_branch.display_name();
                        let current = branch.upstream.as_deref() == Some(format!("refs/{}", remote_branch.name).as_str());
                        if ui.add_enabled(idle, egui::Button::selectable(current, name.clone())).clicked() {
                            ui.close();
                            let (branch, tip) = (branch.name.clone(), branch.tip.clone());
                            self.act(tr("Set upstream"), move |client, path| {
                                client
                                    .set_upstream(&branch, Some(&name), &tip, path)
                                    .map(|_| Some(tr_fmt!("{branch} now tracks {name}.", branch = branch, name = name)))
                            });
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(idle && branch.upstream.is_some(), egui::Button::new(tr("Stop tracking"))).clicked() {
                        ui.close();
                        let (branch, tip) = (branch.name.clone(), branch.tip.clone());
                        self.act(tr("Unset upstream"), move |client, path| client.set_upstream(&branch, None, &tip, path).map(|_| None));
                    }
                });
            }
            if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Rename…")))).clicked() {
                ui.close();
                self.dialog = Some(Dialog::input(
                    &tr_fmt!("Rename {branch}", branch = branch.name),
                    tr("New name"),
                    &branch.name,
                    InputKind::RenameBranch(branch.clone()),
                ));
            }
            if multi_delete {
                if ui
                    .add_enabled(
                        idle && snapshot.operation.is_none(),
                        egui::Button::new(format!("{}  {}", icon::TRASH, tr_fmt!("Delete {count} branches…", count = deletable.len()))),
                    )
                    .clicked()
                {
                    ui.close();
                    self.request_delete_selected_branches(snapshot);
                }
            } else if branch.is_current {
                // Git refuses to delete the branch it is on, so NiceGit switches to another first.
                let target = switch_target_for_delete(branch, snapshot);
                let can_delete = idle && snapshot.operation.is_none() && target.is_some();
                let button = ui.add_enabled(can_delete, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Delete…"))));
                let button = if target.is_none() {
                    button.on_disabled_hover_text(tr("Create or check out another local branch before deleting this one."))
                } else {
                    button
                };
                if let (true, Some(target)) = (button.clicked(), target) {
                    ui.close();
                    let merged = crate::app::commit_reaches(&snapshot.commits, &target.tip, &branch.tip) || target.tip == branch.tip;
                    let message = if merged {
                        tr_fmt!(
                            "{branch} is checked out, so NiceGit switches to {target} first, saving uncommitted changes in a stash as checkout does. {branch} is merged into {target}, so no commits are lost.",
                            branch = branch.name,
                            target = target.name
                        )
                    } else {
                        tr_fmt!(
                            "{branch} has commits that are not in {target}, so Git will refuse to delete it and NiceGit will not switch. Merge it into {target} first.",
                            branch = branch.name,
                            target = target.name
                        )
                    };
                    self.confirm(
                        tr_fmt!("Delete branch {branch}?", branch = branch.name),
                        message,
                        tr("Switch and delete"),
                        Pending::SwitchAndDeleteBranch { branch: branch.clone(), target, head: snapshot.head_hash.clone() },
                    );
                }
            } else if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TRASH, tr("Delete…")))).clicked() {
                ui.close();
                let merged = Self::branch_is_merged(branch, snapshot);
                // Like the Mac app, this is Git's safe delete: an unmerged branch is refused.
                // Clean Up Branches can delete unmerged branches after a separate choice.
                let message = if merged {
                    tr("This branch is merged into the current branch, so no commits are lost.").to_string()
                } else {
                    tr_fmt!("This branch has commits that are not in the current branch, so Git will refuse to delete it. Merge it first, or use Clean Up Branches to delete unmerged branches. Its tip is {tip}.", tip = short(&branch.tip))
                };
                self.confirm(
                    tr_fmt!("Delete branch {branch}?", branch = branch.name),
                    message,
                    tr("Delete"),
                    Pending::DeleteBranch { branch: branch.clone(), force: false },
                );
            }
        }
        // Git lists a detached HEAD as a description, not a branch, so it has nothing to hide.
        if !branch.is_detached() {
            if self.hidden_branches().contains(&branch.full_ref()) {
                if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::EYE, tr("Show in graph")))).clicked() {
                    ui.close();
                    self.set_branch_hidden(branch, false);
                }
            } else {
                let hide =
                    ui.add_enabled(idle && !branch.is_current, egui::Button::new(format!("{}  {}", icon::EYE_SLASH, tr("Hide in graph"))));
                let hide = if branch.is_current { hide.on_disabled_hover_text(tr("The current branch is always shown.")) } else { hide };
                if hide.clicked() {
                    ui.close();
                    self.set_branch_hidden(branch, true);
                }
            }
            // Solo shows this branch and HEAD alone, so the current branch can be soloed too.
            if self.solo_branch().as_deref() == Some(branch.full_ref().as_str()) {
                if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::EYE, tr("Stop showing only this branch")))).clicked() {
                    ui.close();
                    self.set_solo_branch(None);
                }
            } else if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::EYE, tr("Show only this branch")))).clicked() {
                ui.close();
                self.set_solo_branch(Some(branch.full_ref()));
            }
        }
        ui.separator();
        if ui.button(format!("{}  {}", icon::COPY, tr("Copy name"))).clicked() {
            ui.close();
            ui.ctx().copy_text(branch.display_name());
        }
        if ui.button(format!("{}  {}", icon::HASH, tr("Copy commit ID"))).clicked() {
            ui.close();
            ui.ctx().copy_text(branch.tip.clone());
        }
        crate::git_ext::commit_link_menu(ui, snapshot, &branch.tip, self.settings.listed_hosts());
    }

    pub fn request_merge(&mut self, source: Branch) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let preview = self.integration_preview(&source, false);
        self.confirm(
            tr_fmt!("Merge {source} into {branch}?", source = source.display_name(), branch = snapshot.current_branch),
            preview,
            tr("Merge"),
            Pending::Merge {
                source,
                branch: snapshot.current_branch.clone(),
                head: snapshot.head_hash.clone(),
                style: MergeStyle::default(),
            },
        );
    }

    pub fn request_rebase(&mut self, onto: Branch) {
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let preview = self.integration_preview(&onto, true);
        self.confirm(
            tr_fmt!("Rebase {branch} onto {onto}?", branch = snapshot.current_branch, onto = onto.display_name()),
            preview,
            tr("Rebase"),
            Pending::Rebase { onto, branch: snapshot.current_branch.clone(), head: snapshot.head_hash.clone() },
        );
    }

    /// The "Reset {current} to {target}" submenu: Soft, Mixed and Hard, each opening the reset
    /// window with that mode chosen.
    fn reset_menu(&mut self, ui: &mut Ui, target: &Branch, current: &str, snapshot: &Snapshot, enabled: bool) {
        let label = format!(
            "{}  {}",
            icon::ARROW_ARC_LEFT,
            tr_fmt!("Reset {current} to {target}", current = current, target = target.display_name())
        );
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button(label, |ui| {
                let danger = crate::theme::of(ui).danger;
                for mode in [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard] {
                    let text = match mode {
                        ResetMode::Soft => egui::RichText::new(tr("Soft: keep changes staged…")),
                        ResetMode::Mixed => egui::RichText::new(tr("Mixed: keep changes unstaged…")),
                        ResetMode::Hard => egui::RichText::new(tr("Hard: discard local changes…")).color(danger),
                    };
                    if ui.button(text).clicked() {
                        ui.close();
                        let window = tools::reset::ResetWindow::new(target.tip.clone(), target.subject.clone(), snapshot).with_mode(mode);
                        self.open_tool(Box::new(window));
                    }
                }
            });
        });
    }

    /// Asks before force pushing the current branch. What the remote would lose is read before the
    /// confirmation opens, so the dialog shows what the push will do.
    pub fn request_force_push(&mut self) {
        let (Some(snapshot), Some(repo)) = (self.snapshot().cloned(), self.repo()) else { return };
        let path = repo.path.clone();
        let (Some(head), Some(upstream)) = (snapshot.head_hash.clone(), snapshot.upstream.clone()) else {
            self.notify(tr("Set an upstream branch before force pushing."), true);
            return;
        };
        let preview = match GitClient::new().force_push_preview(&snapshot, &path) {
            Ok(preview) => preview,
            Err(error) => {
                self.notify(error.to_string(), true);
                return;
            }
        };
        let message = crate::git_ext::force_push_message(&preview, &upstream);
        self.confirm(
            tr_fmt!("Force push {branch}?", branch = snapshot.current_branch),
            message,
            tr("Force push"),
            Pending::ForcePush {
                branch: snapshot.current_branch.clone(),
                head,
                upstream,
                expected_remote_tip: preview.remote_tip,
                addresses: snapshot.remote_push_addresses.clone(),
                understood: false,
            },
        );
    }

    /// A short prediction of a merge or rebase, computed before the confirmation opens.
    fn integration_preview(&self, source: &Branch, rebase: bool) -> String {
        let Some(repo) = self.repo() else { return String::new() };
        match crate::git_ext::merge_preview_text(&source.tip, rebase, &repo.path) {
            Ok(text) => text,
            Err(_) if rebase => {
                tr("Your branch's commits are replayed on top of the other branch. Conflicts stop the rebase for you to resolve or abort.")
                    .into()
            }
            Err(_) => {
                tr("Git merges the branch's commits into your current branch. Conflicts stop the merge for you to resolve or abort.").into()
            }
        }
    }
}

/// The local branch to switch to before deleting the checked-out `branch`: the usual default
/// branch names first, then any other local branch. Branches checked out in another worktree are
/// left out, since Git refuses a second checkout.
pub(crate) fn switch_target_for_delete(branch: &Branch, snapshot: &Snapshot) -> Option<Branch> {
    let elsewhere = |name: &str| snapshot.worktrees.iter().any(|w| w.branch.as_deref() == Some(name) && w.path != snapshot.root_path);
    let candidates: Vec<&Branch> =
        snapshot.branches.iter().filter(|b| !b.is_remote && !b.is_detached() && b.name != branch.name && !elsewhere(&b.name)).collect();
    ["main", "master", "trunk", "develop"]
        .iter()
        .find_map(|name| candidates.iter().find(|b| b.name == *name))
        .or_else(|| candidates.first())
        .map(|b| (*b).clone())
}

#[cfg(test)]
mod tests {
    use super::tag_signature_text;
    use nicegit_core::signature::{CommitSignature, SignatureStatus};

    #[test]
    fn a_tag_signature_line_names_the_status_signer_and_problem() {
        let verified = CommitSignature {
            status: SignatureStatus::Verified,
            signer: "Alice <alice@example.com>".to_string(),
            key: "SHA256:example".to_string(),
            problem: None,
        };
        assert_eq!(tag_signature_text(&verified), "Verified signature — Alice <alice@example.com>");

        let bad = CommitSignature { status: SignatureStatus::Bad, signer: String::new(), key: String::new(), problem: None };
        assert_eq!(tag_signature_text(&bad), "Bad signature: this tag does not match it");

        let unchecked = CommitSignature {
            status: SignatureStatus::Unverifiable,
            signer: String::new(),
            key: String::new(),
            problem: Some("error: gpg.ssh.allowedSignersFile needs to be configured".to_string()),
        };
        assert_eq!(
            tag_signature_text(&unchecked),
            "Signed, but it cannot be verified on this computer\nerror: gpg.ssh.allowedSignersFile needs to be configured"
        );
    }
}
