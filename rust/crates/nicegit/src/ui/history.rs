use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Color32, FontId, RichText, Sense, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::models::short;
use nicegit_core::{Branch, Commit, GitClient, HistoryFilter, Snapshot, Stash, StatusEntry, StatusKind};

use crate::app::{NiceGitApp, Selection};
use crate::graph_view::{self, Entry, Node};
use crate::i18n::{tr, tr_count, tr_fmt};
use crate::settings::HistoryScope;
use crate::theme;
use crate::tools::{self, widgets, Task};
use crate::ui::branch_checks::{check_for, show_dot, DOT_SPACE};
use crate::ui::dialogs::{Dialog, InputKind, Pending};
use crate::ui::history_columns::{self, Column};
use crate::ui::worktree_status::{BranchIndex, OtherCheckouts};

const ROW_HEIGHT: f32 = 34.0;

/// The commits dragged from the graph, as full hashes: the dragged row, or every marked commit when
/// the dragged row is one of them. A local branch takes them as a cherry-pick; nothing else does.
#[derive(Clone)]
pub(crate) struct DraggedCommits(pub Vec<String>);

/// Commits dropped on the checked-out branch, read before their cherry-pick is confirmed: which of
/// them the branch already has. The branch and HEAD are those shown when the drop happened.
pub(crate) struct CherryReview {
    pub path: PathBuf,
    pub branch: String,
    pub head: String,
    pub commits: Vec<String>,
    pub task: Task<nicegit_core::Result<Vec<String>>>,
}

/// A cherry-pick to offer once the checkout started by a drop on another branch has finished.
pub(crate) struct AfterCheckout {
    pub path: PathBuf,
    pub branch: String,
    pub commits: Vec<String>,
}

/// Outlines a row or label that dragged commits would be dropped on.
pub(crate) fn drop_outline(ui: &Ui, rect: egui::Rect) {
    let c = theme::of(ui);
    ui.painter().rect_stroke(rect, 5.0, egui::Stroke::new(2.0, c.accent), egui::StrokeKind::Outside);
}

/// Names what dropping the dragged commits does, beside the pointer, while they are dragged.
fn cherry_pick_drag_label(ctx: &egui::Context) {
    let Some(payload) = egui::DragAndDrop::payload::<DraggedCommits>(ctx) else { return };
    let Some(pointer) = ctx.pointer_latest_pos() else { return };
    let text = match payload.0.as_slice() {
        [one] => tr_fmt!("Cherry-pick {hash}", hash = short(one)),
        many => tr_count("Cherry-pick {count} commit", "Cherry-pick {count} commits", many.len()),
    };
    egui::Area::new(ctx.viewport_id().root_ui_id().with_salt(egui::IdSalt::new("cherry-pick drag label")))
        .order(egui::Order::Tooltip)
        .fixed_pos(pointer + egui::vec2(14.0, 12.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(text);
            });
        });
}

#[derive(Clone, Copy, PartialEq)]
enum LabelKind {
    Head,
    Local,
    Remote,
    /// A local branch shown together with the remote branch it tracks, when both point here.
    Both,
    Tag,
    /// A detached HEAD checked out in another worktree, named by that worktree's folder.
    Worktree,
}

struct Label {
    text: String,
    kind: LabelKind,
    branch: Option<Branch>,
    /// The path of the other worktree that has this label's branch or detached HEAD checked out.
    checked_out: Option<String>,
}

/// Which kinds of label the graph draws. Hiding a kind leaves the pairing of local branches with
/// their upstreams as it is; only the remote label goes.
#[derive(Clone, Copy)]
struct LabelShow {
    remote: bool,
    tags: bool,
}

/// The branch and tag labels for a commit. A local branch and its upstream on the same commit
/// share one label; the pairing compares full ref names, since display names are ambiguous.
/// A hidden branch has no label, even where a shown branch reaches its commit.
fn labels(commit: &Commit, snapshot: &Snapshot, hidden: &[String], show: LabelShow, others: &OtherCheckouts) -> Vec<Label> {
    // The history builds the index once per frame; anything else builds its own.
    let built;
    let index = match &others.branches_index {
        Some(index) => index,
        None => {
            built = BranchIndex::new(snapshot, hidden);
            &built
        }
    };
    let branch = |position: &usize| &snapshot.branches[*position];
    // The remote branch `upstream` names, when it points at this commit.
    let upstream_at_commit = |upstream: Option<String>| {
        upstream
            .and_then(|upstream| index.remote_refs.get(&upstream).map(branch))
            .filter(|remote| remote.tip == commit.hash)
            .map(Branch::display_name)
    };
    let mut out: Vec<Label> = Vec::new();
    let mut paired: HashSet<String> = HashSet::new();
    let mut remote_labels = Vec::new();
    for reference in &commit.refs {
        if let Some(tag) = reference.strip_prefix("tag: ") {
            if show.tags {
                out.push(Label { text: tag.to_string(), kind: LabelKind::Tag, branch: None, checked_out: None });
            }
        } else if let Some(name) = reference.strip_prefix("HEAD -> ") {
            let branch = index.locals.get(name).map(|position| branch(position).clone());
            let upstream_here = upstream_at_commit(branch.as_ref().and_then(|b| b.upstream.clone()));
            if let Some(remote) = &upstream_here {
                paired.insert(remote.clone());
            }
            out.insert(
                0,
                Label {
                    text: name.to_string(),
                    kind: if upstream_here.is_some() { LabelKind::Both } else { LabelKind::Head },
                    branch,
                    checked_out: None,
                },
            );
        } else if reference == "HEAD" {
            out.insert(0, Label { text: "HEAD".into(), kind: LabelKind::Head, branch: None, checked_out: None });
        } else if let Some(local) = index.locals.get(reference.as_str()).map(branch) {
            let upstream_here = upstream_at_commit(local.upstream.clone());
            if let Some(remote) = &upstream_here {
                paired.insert(remote.clone());
            }
            out.push(Label {
                text: reference.clone(),
                kind: if upstream_here.is_some() { LabelKind::Both } else { LabelKind::Local },
                branch: Some((*local).clone()),
                checked_out: others.branches.get(&local.name).cloned(),
            });
        } else if let Some(remote) = index.remotes.get(reference.as_str()).map(branch) {
            if show.remote {
                remote_labels.push(Label {
                    text: reference.clone(),
                    kind: LabelKind::Remote,
                    branch: Some(remote.clone()),
                    checked_out: None,
                });
            }
        }
        // Anything else, such as a remote's symbolic HEAD, is not shown.
    }
    // A detached HEAD in another worktree names that worktree, since no branch does.
    if let Some((folder, path)) = others.detached.get(&commit.hash) {
        out.push(Label { text: folder.clone(), kind: LabelKind::Worktree, branch: None, checked_out: Some(path.clone()) });
    }
    out.extend(remote_labels.into_iter().filter(|l| !paired.contains(&l.text)));
    out
}

/// The name of a history scope, as the header's menu shows it.
/// The memory key of the graph row that keyboard moves focus last. Arrow keys still move the graph
/// while that row has focus.
pub fn focused_row_key() -> egui::Id {
    egui::Id::unique("graph focused row")
}

/// What a screen reader adds to a commit's row: its short ID, author, age, the labels on it, and
/// whether it is HEAD. Built only when a screen reader is listening.
fn commit_description(commit: &Commit, is_head: bool) -> String {
    let mut parts = vec![tr_fmt!("Commit {id}", id = commit.short_hash), tr_fmt!("by {author}", author = commit.author_name)];
    if !commit.relative_date.is_empty() {
        parts.push(commit.relative_date.clone());
    }
    if !commit.refs.is_empty() {
        parts.push(tr_fmt!("labels {refs}", refs = commit.refs.join(", ")));
    }
    if is_head {
        parts.push("HEAD".into());
    }
    parts.join(", ")
}

fn scope_title(scope: HistoryScope) -> &'static str {
    match scope {
        HistoryScope::All => tr("All branches"),
        HistoryScope::Local => tr("Local branches"),
        HistoryScope::Current => tr("Current branch"),
    }
}

/// A label's icons: what goes before its name (the checked-out mark, or a tag), and where the branch
/// lives, drawn together after the name: a laptop for local, a cloud for remote, both for a local
/// branch shown with the remote branch it tracks.
fn label_icons(label: &Label, others: &OtherCheckouts) -> (String, String) {
    let lead = |glyph: &str| format!("{glyph} ");
    // A thin space keeps the laptop and cloud apart without spreading the label.
    let place = |glyphs: &[&str]| format!(" {}", glyphs.join("\u{2009}"));
    // A coding agent's worktree leads with a robot rather than a folder.
    let other_lead = match label.checked_out.as_ref() {
        Some(path) if others.agents.contains_key(path) => lead(icon::ROBOT),
        Some(_) => lead(icon::FOLDERS),
        None => String::new(),
    };
    match label.kind {
        // The checked-out branch; a detached HEAD has no branch, so no place.
        LabelKind::Head if label.branch.is_some() => (lead(icon::CHECK), place(&[icon::LAPTOP])),
        LabelKind::Head => (lead(icon::CHECK), String::new()),
        // A branch checked out in another worktree leads with the folder that holds it.
        LabelKind::Local => (other_lead, place(&[icon::LAPTOP])),
        LabelKind::Remote => (String::new(), place(&[icon::CLOUD])),
        LabelKind::Both => (other_lead, place(&[icon::LAPTOP, icon::CLOUD])),
        LabelKind::Tag => (lead(icon::TAG), String::new()),
        LabelKind::Worktree => (if other_lead.is_empty() { lead(icon::FOLDERS) } else { other_lead }, String::new()),
    }
}

/// Lines up a row's text with a mid-height baseline.
fn text_at(painter: &egui::Painter, x: f32, y: f32, text: impl ToString, font: FontId, color: Color32) -> egui::Rect {
    painter.text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, text.to_string(), font, color)
}

impl NiceGitApp {
    pub fn history(&mut self, ui: &mut Ui) {
        let Some(repo) = self.repo() else { return };
        let Some(snapshot) = repo.snapshot.clone() else { return };
        let c = theme::of(ui);
        let filter = repo.commit_filter.trim().to_lowercase();
        let marked = repo.marked.clone();
        // Where other worktrees have branches checked out, read once for the whole list.
        let mut others = OtherCheckouts::with_status(&snapshot, &repo.worktree_summaries);
        let total_commits = snapshot.commits.len();

        // A scope change is applied after the frame, once nothing borrows the repository.
        let mut scope_change: Option<HistoryScope> = None;
        let mut show_hidden = false;
        let mut clear_solo = false;
        let idle = self.idle();
        let shown = self.settings.history_scope;
        // A branch shown alone replaces the scope and the hidden branches, so their notes wait. A
        // solo branch that no longer exists is ignored, as the history ignores it.
        let solo = self.solo_branch().and_then(|reference| snapshot.branches.iter().find(|b| b.full_ref() == reference).cloned());
        let hidden = self.hidden_branches();
        others.branches_index = Some(BranchIndex::new(&snapshot, &hidden));
        let hidden_count = if hidden.is_empty() || solo.is_some() {
            0
        } else {
            snapshot.branches.iter().filter(|b| !b.is_detached() && hidden.contains(&b.full_ref())).count()
        };
        // The filter in use, and the Filter menu's fields: what was typed and not applied, or the filter in use.
        let applied_filter = repo.history_filter.clone();
        let mut filter_draft = repo.filter_draft.clone().unwrap_or_else(|| applied_filter.clone());
        let mut filter_change: Option<HistoryFilter> = None;
        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 16, top: 10, bottom: 6 }).show(ui, |ui| {
            // A typical graph pane is under 500 points wide; there the Filter and Show buttons drop
            // their words, keeping their names for hover and accessibility.
            let narrow = ui.available_width() < 540.0;
            let header_button = |ui: &mut egui::Ui, enabled: bool, glyph: &str, name: &str| {
                let text = if narrow { glyph.to_string() } else { format!("{glyph}  {name}") };
                let response = ui.add_enabled(enabled, egui::Button::new(text));
                let name = name.to_string();
                response.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, enabled, name.clone()));
                response
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Commit history")).size(16.0).strong());
                ui.add_space(8.0);
                let mut scope = shown;
                // While a branch is shown alone the scope does not apply, so its menu waits.
                let can_scope = idle && solo.is_none();
                ui.add_enabled_ui(can_scope, |ui| {
                    let response = egui::ComboBox::from_id_salt("history-scope")
                        .width(130.0)
                        .selected_text(scope_title(scope))
                        .show_ui(ui, |ui| {
                            for choice in [HistoryScope::All, HistoryScope::Local, HistoryScope::Current] {
                                ui.selectable_value(&mut scope, choice, scope_title(choice));
                            }
                        })
                        .response;
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, can_scope, tr("Branches shown")));
                    response.on_hover_text(tr("Which branches the graph includes")).on_disabled_hover_text(tr("Show all branches to choose which the graph includes"));
                });
                if scope != shown {
                    scope_change = Some(scope);
                }
                // Author and path filters narrow the history whatever the scope or solo branch.
                let filter_button = header_button(ui, idle, icon::FUNNEL_SIMPLE, tr("Filter…"))
                    .on_hover_text(tr("Show only the commits by an author, or that touch a file or folder"))
                    .on_disabled_hover_text(tr("Wait for the current Git action to finish"));
                egui::Popup::menu(&filter_button).show(|ui| {
                    ui.set_width(260.0);
                    ui.label(RichText::new(tr("Show only commits by an author, or that touch a path.")).small().color(c.muted));
                    ui.label(tr("Author"));
                    let author = ui.add(
                        egui::TextEdit::singleline(&mut filter_draft.author)
                            .hint_text(tr("Name or email"))
                            .desired_width(f32::INFINITY),
                    );
                    author.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter by author")));
                    ui.label(tr("Path"));
                    let path = ui.add(
                        egui::TextEdit::singleline(&mut filter_draft.path)
                            .hint_text(tr("File or folder in the repository"))
                            .desired_width(f32::INFINITY),
                    );
                    path.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter by path")));
                    ui.horizontal(|ui| {
                        if ui.button(tr("Apply")).clicked() {
                            filter_change = Some(filter_draft.clone());
                            ui.close();
                        }
                        if ui.button(tr("Clear")).clicked() {
                            filter_draft = HistoryFilter::default();
                            filter_change = Some(HistoryFilter::default());
                            ui.close();
                        }
                    });
                });
                // What the graph draws. These only change what is drawn, so no Git runs and the menu
                // is never disabled. It stays open while several are toggled.
                let show_button = header_button(ui, true, icon::EYE, tr("Show…"))
                    .on_hover_text(tr("Choose the branch and tag labels the graph draws, and whether stashes are shown"));
                egui::Popup::menu(&show_button).close_behavior(egui::containers::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.set_width(240.0);
                    ui.label(RichText::new(tr("Show in the graph")).small().color(c.muted));
                    ui.checkbox(&mut self.settings.show_remote_labels, tr("Remote branch labels"))
                        .on_hover_text(tr("Labels such as origin/main. A local branch that tracks one keeps its label."));
                    ui.checkbox(&mut self.settings.show_tag_labels, tr("Tag labels"));
                    ui.checkbox(&mut self.settings.show_stashes, tr("Stashes"))
                        .on_hover_text(tr("Each stash as a row above the commit it was made on, when that commit is loaded"));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more = if snapshot.has_more_commits { "+" } else { "" };
                    let count = RichText::new(tr_fmt!("{total}{more} commits", total = total_commits, more = more)).small().monospace().color(c.muted);
                    let needed = egui::WidgetText::from(count.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Small).size().x;
                    // In a narrow pane the count gives way rather than overlap the buttons.
                    if ui.available_width() >= needed {
                        ui.label(count);
                    }
                });
            });
            if let Some(branch) = &solo {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr_fmt!("Showing only {branch}.", branch = branch.display_name())).small().color(c.muted));
                    if ui.add_enabled(idle, egui::Link::new(tr("Show all"))).clicked() {
                        clear_solo = true;
                    }
                });
            }
            if shown != HistoryScope::All && solo.is_none() {
                ui.horizontal(|ui| {
                    let what = match shown {
                        HistoryScope::Current => tr("Showing the current branch and its upstream."),
                        _ => tr("Showing local branches."),
                    };
                    ui.label(RichText::new(what).small().color(c.muted));
                    if ui.add_enabled(idle, egui::Link::new(tr("Show all branches"))).clicked() {
                        scope_change = Some(HistoryScope::All);
                    }
                });
            }
            // Hidden branches are not in the Current scope's history, so the note waits for the others.
            if hidden_count > 0 && shown != HistoryScope::Current {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr_count("{count} branch hidden.", "{count} branches hidden.", hidden_count)).small().color(c.muted));
                    if ui.add_enabled(idle, egui::Link::new(tr("Show all"))).clicked() {
                        show_hidden = true;
                    }
                });
            }
            self.outdated_notice(ui, idle);
            if !applied_filter.is_empty() {
                ui.horizontal(|ui| {
                    let mut parts = Vec::new();
                    if let Some(author) = applied_filter.author_text() {
                        parts.push(tr_fmt!("by {author}", author = author));
                    }
                    if let Some(path) = applied_filter.path_text() {
                        parts.push(tr_fmt!("touching {path}", path = path));
                    }
                    ui.label(RichText::new(tr_fmt!("Showing commits {filters}.", filters = parts.join(" · "))).small().color(c.muted));
                    if ui.add_enabled(idle, egui::Link::new(tr("Clear filters"))).clicked() {
                        filter_change = Some(HistoryFilter::default());
                    }
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let search_width = if narrow { 140.0 } else { 170.0 };
                let search_text = if narrow { tr("Search history") } else { tr("Search all history") };
                // A border, as on other text fields, so the light theme's white field reads as one.
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(1.0, c.border))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - search_width - 16.0).max(80.0));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::FUNNEL_SIMPLE).color(c.muted));
                            let filter = &mut self.repos[self.active].commit_filter;
                            let field = ui
                                .add(
                                    egui::TextEdit::singleline(filter)
                                        .hint_text(tr("Filter loaded commits"))
                                        .frame(egui::Frame::NONE)
                                        .desired_width(f32::INFINITY),
                                )
                                .on_hover_text(tr("Matches each commit's message, author, ID, branches, and tags"));
                            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Filter loaded commits")));
                        });
                    });
                let search = ui
                    .add_sized([search_width, 28.0], egui::Button::new(format!("{}  {search_text}", icon::MAGNIFYING_GLASS)))
                    .on_hover_text(tr("Search all history (Shift-Ctrl/Cmd-F)"));
                search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Search all history")));
                if search.clicked() {
                    self.open_tool(Box::new(tools::commit_search::CommitSearchWindow::new()));
                }
            });
            if !marked.is_empty() {
                ui.add_space(4.0);
                // Wraps onto a second line in a narrow graph pane, rather than running off its edge.
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}  {}", icon::CHECK_SQUARE, tr_fmt!("{count} commits selected", count = marked.len()))).color(c.accent));
                    let can = self.idle() && snapshot.operation.is_none() && snapshot.is_on_branch() && snapshot.status.is_empty();
                    if widgets::primary_button(ui, tr("Cherry-pick"), can)
                        .on_disabled_hover_text(tr("Commit or stash your changes first"))
                        .clicked()
                    {
                        self.confirm(
                            tr_fmt!("Cherry-pick {count} commits?", count = marked.len()),
                            tr_fmt!(
                                "They are applied to {branch} oldest first. Conflicts stop the sequence for you to resolve or abort.",
                                branch = snapshot.current_branch
                            ),
                            tr("Cherry-pick"),
                            Pending::CherryPick {
                                commits: marked.iter().cloned().collect(),
                                branch: snapshot.current_branch.clone(),
                                head: snapshot.head_hash.clone(),
                            },
                        );
                    }
                    // Squash and Drop open the interactive rebase window with the commits arranged, so
                    // nothing is rewritten until its own Rewrite button is clicked.
                    let rewritable = tools::interactive_rebase::selection_base(&marked, &snapshot).is_some();
                    let rewrite_reason = if !can {
                        tr("Commit or stash your changes first")
                    } else if !rewritable {
                        tr("The selected commits must be in the loaded history, and none can be a merge")
                    } else {
                        tr("Select at least two commits to squash")
                    };
                    if ui
                        .add_enabled(can && rewritable && marked.len() >= 2, egui::Button::new(tr("Squash…")))
                        .on_hover_text(tr("Combine the selected commits into one, in the interactive rebase window to review"))
                        .on_disabled_hover_text(rewrite_reason)
                        .clicked()
                    {
                        self.open_tool(Box::new(tools::interactive_rebase::InteractiveRebaseWindow::squash(&marked, &snapshot)));
                    }
                    let drop_reason = if !can {
                        tr("Commit or stash your changes first")
                    } else {
                        tr("The selected commits must be in the loaded history, and none can be a merge")
                    };
                    if ui
                        .add_enabled(can && rewritable, egui::Button::new(tr("Drop…")))
                        .on_hover_text(tr("Remove the selected commits and their changes, in the interactive rebase window to review"))
                        .on_disabled_hover_text(drop_reason)
                        .clicked()
                    {
                        self.open_tool(Box::new(tools::interactive_rebase::InteractiveRebaseWindow::drop_commits(&marked, &snapshot)));
                    }
                    if ui
                        .add_enabled(can, egui::Button::new(tr("Revert…")))
                        .on_hover_text(tr("Undo the selected commits with new commits, newest first"))
                        .on_disabled_hover_text(tr("Commit or stash your changes first"))
                        .clicked()
                    {
                        self.confirm(
                            tr_fmt!("Revert {count} commits?", count = marked.len()),
                            tr_fmt!(
                                "New commits on {branch} undo the changes from {count} commits, newest first. The original commits stay in history. Conflicts stop the sequence for you to resolve or abort.",
                                branch = snapshot.current_branch,
                                count = marked.len()
                            ),
                            tr("Revert"),
                            Pending::RevertMany {
                                commits: marked.iter().cloned().collect(),
                                branch: snapshot.current_branch.clone(),
                                head: snapshot.head_hash.clone(),
                            },
                        );
                    }
                    if ui.button(tr("Clear")).clicked() {
                        self.repos[self.active].marked.clear();
                    }
                });
            }
        });
        // What the menu shows is kept until it is applied, so a menu closed unapplied keeps its text.
        if let Some(repo) = self.repos.get_mut(self.active) {
            repo.filter_draft = Some(filter_draft.clone()).filter(|draft| *draft != repo.history_filter);
        }
        if let Some(filter) = filter_change {
            // Like a scope change, a deliberate reload, so the graph shows the commits at once.
            self.set_history_filter(filter);
        }
        if let Some(scope) = scope_change {
            // Like Command-R, a deliberate reload, so the graph shows the new branches at once.
            self.settings.history_scope = scope;
            self.load(true);
        }
        if show_hidden {
            self.show_all_branches();
        }
        if clear_solo {
            self.set_solo_branch(None);
        }
        cherry_pick_drag_label(ui.ctx());

        let dirty = !snapshot.status.is_empty();
        // Stashes are drawn only in the unfiltered history: a filtered one would show a stash above
        // a commit the filter did not pick, and a stash is no commit to match.
        let stashes_shown = self.settings.show_stashes && filter.is_empty() && applied_filter.is_empty();
        let entries: Vec<Entry> = match self.repo() {
            Some(repo) if filter.is_empty() => {
                let stashes: &[Stash] = if stashes_shown { &snapshot.stashes } else { &[] };
                graph_view::with_stashes(&repo.rows, |index| repo.commit_at(index).map(|c| c.hash.as_str()), stashes)
            }
            Some(repo) => (0..repo.rows.len())
                .filter(|&index| {
                    repo.commit_at(index).is_some_and(|commit| {
                        commit.subject.to_lowercase().contains(&filter)
                            || commit.author_name.to_lowercase().contains(&filter)
                            || commit.hash.starts_with(&filter)
                            || commit.refs.iter().any(|r| r.to_lowercase().contains(&filter))
                    })
                })
                .map(Entry::Commit)
                .collect(),
            None => Vec::new(),
        };
        // Column headers, which resize the columns and choose which are shown. The graph is wide
        // enough for the stash nodes beside the lanes too.
        let lanes = self.repo().map(|r| r.lanes).unwrap_or(1).max(graph_view::stash_lanes(&entries));
        let graph_width = graph_view::width_for(lanes).clamp(44.0, 240.0);
        history_columns::header(ui, &mut self.settings.history_columns, graph_width, ROW_HEIGHT);

        let show_more = snapshot.has_more_commits && filter.is_empty();
        let count = entries.len() + usize::from(show_more);
        let background = ui.visuals().window_fill;

        // Scroll the selected row into view when it changed by keyboard or from elsewhere.
        let mut scroll_area = egui::ScrollArea::vertical().id_salt("history").auto_shrink(false);
        if self.repo().is_some_and(|r| r.scroll_to_selection) {
            let selected_index = self.repo().and_then(|repo| match &repo.selection {
                Selection::Commit { hash, .. } | Selection::CommitFile { hash, .. } => entries
                    .iter()
                    .position(|entry| matches!(entry, Entry::Commit(i) if repo.commit_at(*i).is_some_and(|c| &c.hash == hash))),
                Selection::Stash { hash, .. } => entries.iter().position(
                    |entry| matches!(entry, Entry::Stash(row) if snapshot.stashes.get(row.stash).is_some_and(|s| &s.hash == hash)),
                ),
                Selection::WorkingTree | Selection::Change { .. } if dirty => Some(0),
                _ => None,
            });
            let view_id = ui.make_persistent_id("history_view");
            let (offset, height): (f32, f32) = ui.data(|d| d.get_temp(view_id)).unwrap_or((0.0, 400.0));
            if let Some(index) = selected_index {
                let y = index as f32 * ROW_HEIGHT;
                if y < offset || y + ROW_HEIGHT > offset + height {
                    scroll_area = scroll_area.vertical_scroll_offset((y - height / 2.0).max(0.0));
                }
            }
            self.repos[self.active].scroll_to_selection = false;
        }

        // Scrolling down to the last row loads the next page of history by itself; a history that
        // fits without scrolling keeps the button, so nothing loads unasked.
        let scrolled = ui.data(|d| d.get_temp::<(f32, f32)>(ui.make_persistent_id("history_view"))).is_some_and(|(offset, _)| offset > 0.0);
        let mut load_older = false;
        let output = scroll_area.show_rows(ui, ROW_HEIGHT, count, |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for position in range {
                let Some(entry) = entries.get(position) else {
                    ui.horizontal(|ui| {
                        let left = ui.max_rect().left();
                        let layout = self.settings.history_columns.layout(left, left + ui.available_width(), graph_width);
                        ui.add_space(layout.message().min - left);
                        let clicked = ui
                            .add_enabled(
                                self.idle(),
                                egui::Button::new(format!("{}  {}", icon::CARET_DOUBLE_DOWN, tr("Load older history"))),
                            )
                            .clicked();
                        load_older = clicked || scrolled;
                    });
                    continue;
                };
                match entry {
                    Entry::Commit(index) => {
                        self.history_row(ui, *index, position, &snapshot, &others, graph_width, background, filter.is_empty(), &marked)
                    }
                    Entry::Stash(row) => self.stash_row(ui, row, position, &snapshot, graph_width, background),
                }
            }
        });
        if load_older && self.idle() && self.repo().is_some_and(|r| !r.loading) {
            self.repos[self.active].history_limit += crate::app::PAGE;
            self.load(false);
        }
        let view_id = ui.make_persistent_id("history_view");
        ui.data_mut(|d| d.insert_temp(view_id, (output.state.unclamped_offset().y, output.inner_rect.height())));
        // A row cut by the bottom edge fades out, so it reads as more history below rather than
        // a broken row.
        if more_below(output.state.unclamped_offset().y, output.inner_rect.height(), output.content_size.y) {
            paint_fade(ui.painter(), output.inner_rect, background);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn history_row(
        &mut self,
        ui: &mut Ui,
        index: usize,
        position: usize,
        snapshot: &Snapshot,
        others: &OtherCheckouts,
        graph_width: f32,
        background: Color32,
        draw_graph: bool,
        marked: &std::collections::BTreeSet<String>,
    ) {
        let c = theme::of(ui);
        let Some(repo) = self.repo() else { return };
        let Some(row) = repo.rows.get(index).cloned() else { return };
        let hidden = self.hidden_branches();
        let dirty = repo.dirty();
        let is_working_tree = dirty && index == 0;
        let commit = repo.commit_at(index).cloned();
        let selection = repo.selection.clone();
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), Sense::click_and_drag());
        // The row is painted, so describe it for screen readers and UI tests. Its name is the subject,
        // which tests and screen readers find it by; the commit's details are its description.
        let description = match &commit {
            Some(commit) => commit.subject.clone(),
            None => tr("Working tree").to_string(),
        };
        let selected = matches!(&selection, Selection::Commit { hash, .. } if commit.as_ref().is_some_and(|c| &c.hash == hash));
        let head_hash = self.snapshot().and_then(|s| s.head_hash.as_deref());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &description));
        crate::tools::widgets::mark_selected(ui.ctx(), response.id, selected);
        // A keyboard move focuses the selected row one frame later, so a screen reader announces it.
        // egui moves focus with the arrow keys at the end of the frame they are pressed, which would
        // take a row focused in that frame away again.
        let mut row_focused = ui.memory(|m| m.has_focus(response.id));
        if selected && repo.focus_row_in == 1 && !row_focused {
            response.request_focus();
            row_focused = true;
        }
        if row_focused {
            // A focused row keeps the arrow keys for the graph, so they move the selection and not the focus.
            let keys = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, keys));
            ui.ctx().data_mut(|d| d.insert_temp(focused_row_key(), response.id));
        }
        crate::tools::widgets::describe(ui.ctx(), response.id, || match &commit {
            Some(commit) => commit_description(commit, head_hash == Some(commit.hash.as_str())),
            None => String::new(),
        });
        // Only rows scrolled out of view are skipped. A frame egui is about to discard reports the
        // ui as invisible, and skipping its rows there would drop the labels' and rows' open menus.
        if !rect.intersects(ui.clip_rect()) {
            return;
        }
        let lane_color = theme::graph_color(row.color);
        let selected = match (&selection, &commit) {
            (Selection::Commit { hash, .. } | Selection::CommitFile { hash, .. }, Some(commit)) => *hash == commit.hash,
            (Selection::WorkingTree | Selection::Change { .. }, None) => true,
            _ => false,
        };
        let is_marked = commit.as_ref().is_some_and(|c| marked.contains(&c.hash));
        let painter = ui.painter().with_clip_rect(rect);
        let layout = self.settings.history_columns.layout(rect.left(), rect.right(), graph_width);
        let cell = |span: egui::Rangef| egui::Rect::from_x_y_ranges(span, rect.y_range());
        let message_left = layout.message().min;
        let message_rect = egui::Rect::from_min_max(egui::pos2(message_left - 4.0, rect.top()), rect.max);
        // A band in the line's colour, stronger when selected.
        // Only the selected or hovered row is tinted, so selection stands out; every row keeps
        // its lane-coloured bar.
        let alpha = if selected || is_marked {
            58
        } else if response.hovered() {
            24
        } else {
            0
        };
        // The tint spans the whole row, labels and graph too, so a selection reads as one band:
        // a rounded pill inset from the card's edges, outlined when selected.
        let band = rect.shrink2(egui::vec2(4.0, 1.0));
        if selected {
            // The selection slides in from the row it was on, over the list rather than this row.
            let band = slid_selection(ui, band, position);
            let list = ui.painter();
            list.rect_filled(band, 7.0, Color32::from_rgba_unmultiplied(lane_color.r(), lane_color.g(), lane_color.b(), alpha));
            let edge = Color32::from_rgba_unmultiplied(lane_color.r(), lane_color.g(), lane_color.b(), 110);
            list.rect_stroke(band, 7.0, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        } else {
            painter.rect_filled(band, 7.0, Color32::from_rgba_unmultiplied(lane_color.r(), lane_color.g(), lane_color.b(), alpha));
        }
        painter.rect_filled(egui::Rect::from_min_size(message_rect.min, egui::vec2(3.0, ROW_HEIGHT)), 0.0, lane_color);

        let graph_rect = layout.get(Column::Graph).map(cell);
        let initials = commit.as_ref().map(|c| graph_view::initials(&c.author_name)).unwrap_or_default();
        let node = if is_working_tree {
            Node::WorkingTree
        } else {
            Node::Commit { initials: &initials, merge: commit.as_ref().is_some_and(|c| c.parents.len() > 1) }
        };
        if let Some(graph_rect) = graph_rect {
            if draw_graph {
                graph_view::paint_row(&ui.painter().with_clip_rect(graph_rect), graph_rect, &row, node, background);
            } else {
                let single = nicegit_core::graph::GraphRow { lane: 0, lane_count: 1, segments: vec![], color: row.color, line: row.line };
                graph_view::paint_row(&ui.painter().with_clip_rect(graph_rect), graph_rect, &single, node, background);
            }
        }

        let y = rect.center().y;
        let body = FontId::proportional(13.5);
        let small = FontId::proportional(11.5);
        let mono = FontId::monospace(11.5);
        let text = ui.visuals().text_color();
        let subject_right = layout.message().max - 8.0;

        if is_working_tree {
            let count = snapshot.status.len();
            if let Some(refs) = layout.get(Column::Refs) {
                let label = format!("{}  {}", icon::PENCIL_SIMPLE, tr("Working tree"));
                text_at(&painter.with_clip_rect(cell(refs)), refs.min + 18.0, y, label, body.clone(), c.accent);
            }
            let subject = tr_count("{count} uncommitted file", "{count} uncommitted files", count);
            let clip = egui::Rect::from_min_max(egui::pos2(message_left, rect.top()), egui::pos2(subject_right, rect.bottom()));
            text_at(&painter.with_clip_rect(clip), message_left + 10.0, y, subject, FontId::proportional(13.5), text);
            // Beside the message when there is room; it already says the files are uncommitted.
            let note = painter.layout_no_wrap(tr("Not committed yet").into(), small, c.muted);
            if let Some(trailing) = layout.trailing().filter(|span| span.span() >= note.size().x + 20.0) {
                painter.galley(egui::pos2(trailing.max - 12.0 - note.size().x, y - note.size().y / 2.0), note, c.muted);
            }
            if response.clicked() {
                self.select_working_tree();
            }
            return;
        }
        let Some(commit) = commit else { return };

        // Branch and tag labels, joined to the node by a line in the lane colour.
        let show = LabelShow { remote: self.settings.show_remote_labels, tags: self.settings.show_tag_labels };
        let all_labels = labels(&commit, snapshot, &hidden, show, others);
        // The open requests' checks: a label of a branch with one takes a dot before its name.
        let requests = self.shown_requests();
        let mut check_dots = Vec::new();
        let mut branch_pills: Vec<(egui::Rect, Branch, Option<String>)> = Vec::new();
        // Whether a coding agent has uncommitted work on a branch labelled here.
        let mut agent_working = false;
        let mut tag_pills: Vec<(egui::Rect, String)> = Vec::new();
        let mut worktree_pills: Vec<(egui::Rect, String)> = Vec::new();
        if let (false, Some(refs)) = (all_labels.is_empty(), layout.get(Column::Refs)) {
            let painter = painter.with_clip_rect(cell(refs));
            let mut x = refs.min + 10.0;
            let label_limit = refs.max - 8.0;
            let shown = all_labels.len().min(2);
            let mut last_right = x;
            for (i, label) in all_labels.iter().take(shown).enumerate() {
                let remaining = all_labels.len() - shown;
                let suffix = if i == shown - 1 && remaining > 0 { format!(" +{remaining}") } else { String::new() };
                let (lead, place) = label_icons(label, others);
                let check = check_for(requests.as_deref(), label.branch.as_ref());
                let dot_space = if check.is_some() { DOT_SPACE } else { 0.0 };
                let available = (label_limit - x - 6.0).max(30.0);
                // Every label carries where it lives, after its name: a laptop for local, a cloud for
                // remote, both side by side for a paired branch.
                // Long names lose their middle, not their end, so names that share a prefix
                // stay distinguishable; the full name is in the label's tooltip.
                let fits = |text: &str| {
                    painter.layout_no_wrap(format!("{lead}{text}{place}{suffix}"), small.clone(), Color32::WHITE).size().x
                        <= available - 12.0 - dot_space
                };
                // The last part of a name is what tells branches apart, so a prefix such as
                // "feature/" goes first, before the middle of what remains.
                let short = label.text.rsplit_once('/').map(|(_, last)| format!("…/{last}"));
                let length = label.text.chars().count();
                let text = std::iter::once(label.text.clone())
                    .chain(short.clone())
                    .chain((4..=length.min(40)).rev().map(|max| middle_ellipsis(short.as_deref().unwrap_or(&label.text), max)))
                    .find(|text| fits(text))
                    .unwrap_or_else(|| middle_ellipsis(&label.text, 4));
                let full = format!("{lead}{text}{place}{suffix}");
                let galley = painter.layout_no_wrap(
                    truncate_to(&painter, &full, available - 12.0 - dot_space, small.clone()),
                    small.clone(),
                    Color32::WHITE,
                );
                let pill = egui::Rect::from_min_size(egui::pos2(x, y - 10.0), egui::vec2(galley.size().x + 12.0 + dot_space, 20.0));
                let fill = match label.kind {
                    LabelKind::Tag => c.tag,
                    _ => shade(lane_color, 0.78),
                };
                painter.rect_filled(pill, 5.0, fill);
                if label.kind == LabelKind::Head || label.kind == LabelKind::Both && label.branch.as_ref().is_some_and(|b| b.is_current) {
                    painter.rect_stroke(pill, 5.0, egui::Stroke::new(1.5, Color32::WHITE.gamma_multiply(0.85)), egui::StrokeKind::Inside);
                }
                painter.galley(egui::pos2(pill.left() + 6.0 + dot_space, y - galley.size().y / 2.0), galley, Color32::WHITE);
                // A shortened name opens out to its full length while the pointer rests on it,
                // drawn above the rows so it can run past its column.
                if text != label.text && ui.rect_contains_pointer(pill.intersect(cell(refs))) {
                    let whole = painter.layout_no_wrap(format!("{lead}{}{place}{suffix}", label.text), small.clone(), Color32::WHITE);
                    let open = egui::Rect::from_min_size(pill.min, egui::vec2(whole.size().x + 12.0 + dot_space, pill.height()));
                    let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("history-full-label")));
                    top.rect_filled(open.expand(3.0), 8.0, ui.visuals().window_fill.gamma_multiply(0.9));
                    top.rect_filled(open, 5.0, fill);
                    top.galley(egui::pos2(open.left() + 6.0 + dot_space, y - whole.size().y / 2.0), whole, Color32::WHITE);
                }
                if let Some(check) = check {
                    check_dots.push((egui::pos2(pill.left() + 6.0 + DOT_SPACE / 2.0, y), check, i));
                }
                let tooltip = label.checked_out.as_ref().map(|path| {
                    let name = label.branch.as_ref().map_or_else(|| label.text.clone(), |b| b.display_name());
                    let place = tr_fmt!("Checked out in worktree {path}", path = path);
                    match others.agents.get(path) {
                        Some(agent) if agent.working() => format!(
                            "{name}\n{place}\n{}",
                            tr_fmt!("{agent} is working here: {count} changed files", agent = agent.name, count = agent.changed)
                        ),
                        Some(agent) => format!("{name}\n{place}\n{}", tr_fmt!("Made by {agent}, with no changes yet", agent = agent.name)),
                        None => format!("{name}\n{place}"),
                    }
                });
                if label.checked_out.as_ref().and_then(|path| others.agents.get(path)).is_some_and(|agent| agent.working()) {
                    agent_working = true;
                }
                match label.branch.as_ref() {
                    Some(branch) => branch_pills.push((pill, branch.clone(), tooltip)),
                    None if label.kind == LabelKind::Tag => tag_pills.push((pill, label.text.clone())),
                    None if label.kind == LabelKind::Worktree => {
                        let path = label.checked_out.clone().unwrap_or_default();
                        worktree_pills.push((pill, tr_fmt!("Worktree {path} (detached)", path = path)));
                    }
                    None => {}
                }
                last_right = pill.right();
                x = pill.right() + 4.0;
                if x > label_limit - 30.0 {
                    break;
                }
            }
            // The line runs on into the graph to the commit's node.
            let node_x = graph_rect
                .map(|graph_rect| graph_view::lane_x(graph_rect, if draw_graph { row.lane } else { 0 }) - graph_view::NODE_RADIUS - 2.0);
            if let Some(node_x) = node_x.filter(|&x| x > last_right + 2.0) {
                painter.line_segment(
                    [egui::pos2(last_right + 2.0, y), egui::pos2(node_x, y)],
                    egui::Stroke::new(1.5, lane_color.gamma_multiply(0.8)),
                );
            }
        }

        // A coding agent at work on this commit's branch: a ring breathes around the node.
        if let (true, Some(graph_rect)) = (agent_working, graph_rect) {
            let lane = if draw_graph { row.lane } else { 0 };
            let center = egui::pos2(graph_view::lane_x(graph_rect, lane), y);
            let still = ui.style().animation_time == 0.0;
            let time = ui.input(|i| i.time);
            let breath = if still { 0.6 } else { 0.5 + 0.5 * (time * std::f64::consts::TAU / 1.8).sin() as f32 };
            let ring = graph_view::NODE_RADIUS + 3.0 + 2.5 * breath;
            ui.painter().with_clip_rect(graph_rect).circle_stroke(
                center,
                ring,
                egui::Stroke::new(2.0, c.accent.gamma_multiply(0.35 + 0.5 * breath)),
            );
            if !still {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
        }

        // Subject, tr("You are here"), author, date, and ID.
        let is_head = snapshot.head_hash.as_deref() == Some(commit.hash.as_str());
        let subject_rect = egui::Rect::from_min_max(egui::pos2(message_left + 10.0, rect.top()), egui::pos2(subject_right, rect.bottom()));
        let subject_painter = painter.with_clip_rect(subject_rect);
        let subject_font = if is_head { FontId::new(13.5, egui::FontFamily::Proportional) } else { body.clone() };
        let subject = truncate_to(&subject_painter, &commit.subject, subject_rect.width(), subject_font.clone());
        let drawn = text_at(&subject_painter, subject_rect.left(), y, subject, subject_font, text);
        if is_head && drawn.right() + 90.0 < subject_right {
            text_at(&painter, drawn.right() + 10.0, y, tr("You are here"), FontId::proportional(11.0), c.accent);
        }
        for (column, text, font) in [
            (Column::Author, commit.author_name.as_str(), small.clone()),
            (Column::Date, commit.relative_date.as_str(), small.clone()),
            (Column::Id, commit.short_hash.as_str(), mono.clone()),
        ] {
            if let Some(span) = layout.get(column) {
                let painter = painter.with_clip_rect(cell(span));
                let text = truncate_to(&painter, text, span.span() - 16.0, font.clone());
                painter.text(egui::pos2(span.min + 8.0, y), egui::Align2::LEFT_CENTER, text, font, c.muted);
            }
        }

        // Drop a branch label onto the current branch's commit to merge or rebase.
        let can_switch = self.idle() && snapshot.operation.is_none();
        // A label takes the pointer over the row, so a click on it selects the commit as a click
        // on the row does, and its right-click opens the branch's menu rather than the commit's.
        let mut label_clicked = false;
        for (index, (pill, branch, tooltip)) in branch_pills.into_iter().enumerate() {
            let label = ui.interact(pill, ui.scope_id().with(("label", &commit.hash, index)), Sense::click_and_drag());
            let name = tr_fmt!("Branch label {name}", name = branch.display_name());
            label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            label_clicked |= label.clicked();
            // A double-click switches to the branch, as in the sidebar. A branch checked out in
            // another worktree carries a tooltip naming it, and Git refuses a second checkout.
            if label.double_clicked() && !branch.is_current && can_switch && tooltip.is_none() {
                self.checkout(branch.clone());
            }
            let label = label.on_hover_text(tooltip.unwrap_or_else(|| branch.display_name()));
            // Drag a branch label onto the current commit to merge it in or rebase onto it.
            if !branch.is_current && branch.name != commit.hash {
                label.dnd_set_drag_payload(branch.clone());
            }
            // Dragged commits are cherry-picked onto a local branch. The hover check comes first, so
            // a release takes only a payload this label accepts.
            if !branch.is_remote && label.dnd_hover_payload::<DraggedCommits>().is_some() {
                drop_outline(ui, pill);
                if let Some(commits) = label.dnd_release_payload::<DraggedCommits>() {
                    self.drop_commits_on_branch(commits.0.clone(), branch.clone());
                }
            }
            label.context_menu(|ui| self.branch_menu(ui, &branch, snapshot, can_switch));
        }
        // A check dot is drawn over its label and takes its clicks, as it was added after the label.
        for (center, check, index) in check_dots {
            let id = ui.scope_id().with(("check", &commit.hash, index));
            if show_dot(ui, center, id, &check.dot, &c).clicked() {
                self.open_request_checks(check.forge, check.request);
            }
        }
        // Tag labels are named for screen readers and tests; hovering passes through to the row.
        for (index, (pill, tooltip)) in worktree_pills.into_iter().enumerate() {
            let worktree = ui.interact(pill, ui.scope_id().with(("worktree", &commit.hash, index)), Sense::hover());
            worktree.on_hover_text(tooltip);
        }
        for (index, (pill, name)) in tag_pills.into_iter().enumerate() {
            let tag = ui.interact(pill, ui.scope_id().with(("tag", &commit.hash, index)), Sense::hover());
            tag.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tr_fmt!("Tag {name}", name = name)));
        }
        if is_head && snapshot.is_on_branch() && response.dnd_hover_payload::<Branch>().is_some() {
            if let Some(source) = response.dnd_release_payload::<Branch>() {
                if self.idle() && snapshot.operation.is_none() && !source.is_current {
                    self.dialog = Some(Dialog::Integrate { source: (*source).clone() });
                }
            }
        }
        let response = response.on_hover_text_at_pointer(format!("{}\n{} <{}>", commit.subject, commit.author_name, commit.author_email));
        // Past egui's drag threshold, the row (or every marked commit, when the row is one) is dragged
        // onto a local branch to cherry-pick it. A plain click or a Command-click is not a drag.
        if response.drag_started() {
            let commits = if is_marked { marked.iter().cloned().collect() } else { vec![commit.hash.clone()] };
            response.dnd_set_drag_payload(DraggedCommits(commits));
        }
        if response.clicked() || label_clicked {
            let toggle = ui.input(|i| i.modifiers.command);
            if toggle {
                let repo = &mut self.repos[self.active];
                if !repo.marked.remove(&commit.hash) {
                    repo.marked.insert(commit.hash.clone());
                }
            } else {
                self.repos[self.active].marked.clear();
                self.select_commit(commit.hash.clone());
            }
        }
        response.context_menu(|ui| self.commit_menu(ui, &commit, snapshot, can_switch));
    }

    /// Cherry-picks dropped commits onto a local branch. On the checked-out branch the confirmation
    /// comes after the guards and a read of what the branch already has. Another branch is checked
    /// out first, after its own confirmation, and the cherry-pick is confirmed once it is checked out.
    pub(crate) fn drop_commits_on_branch(&mut self, commits: Vec<String>, target: Branch) {
        if target.is_current {
            self.begin_cherry_pick_review(commits);
            return;
        }
        if self.busy.is_some() {
            self.notify(tr("Wait for the current Git action to finish before cherry-picking."), true);
            return;
        }
        let Some(snapshot) = self.repo().and_then(|repo| repo.snapshot.clone()) else { return };
        if snapshot.operation.is_some() {
            self.notify(tr("Finish or abort the current Git operation before switching branches."), true);
            return;
        }
        let name = target.display_name();
        let count = commits.len();
        let commit_count = tr_count("{count} commit", "{count} commits", count);
        self.confirm(
            tr_fmt!("Check out {name} and cherry-pick {commits}?", name = name, commits = commit_count),
            tr_fmt!(
                "NiceGit switches to {name} first, saving uncommitted changes in a stash as checkout does. Then you confirm the cherry-pick on {name}.",
                name = name
            ),
            tr("Check out"),
            Pending::CheckOutAndCherryPick { branch: target, commits },
        );
    }

    /// Starts a cherry-pick of dropped commits onto the checked-out branch, after the guards the
    /// Cherry-pick button has. The commits the branch already has are read in the background, and
    /// the confirmation opens when that read finishes.
    fn begin_cherry_pick_review(&mut self, commits: Vec<String>) {
        if self.busy.is_some() {
            self.notify(tr("Wait for the current Git action to finish before cherry-picking."), true);
            return;
        }
        let Some(repo) = self.repo() else { return };
        let Some(snapshot) = repo.snapshot.clone() else { return };
        let path = repo.path.clone();
        if snapshot.operation.is_some() {
            self.notify(tr("Finish or abort the current Git operation before cherry-picking."), true);
            return;
        }
        if !snapshot.is_on_branch() {
            self.notify(tr("Check out a branch before cherry-picking."), true);
            return;
        }
        if !snapshot.status.is_empty() {
            self.notify(tr("Commit or stash your changes before cherry-picking."), true);
            return;
        }
        let Some(head) = snapshot.head_hash.clone() else { return };
        let context = self.worker.context.clone();
        let (read_path, read_head, read_commits) = (path.clone(), head.clone(), commits.clone());
        self.busy = Some("Read commits".into());
        let task = Task::spawn(&context, move || GitClient::new().commits_reachable_from(&read_commits, &read_head, &read_path));
        self.pending_cherry_review = Some(CherryReview { path, branch: snapshot.current_branch.clone(), head, commits, task });
    }

    /// Opens the cherry-pick confirmation once the read of the branch's commits has finished. The
    /// commits it already has are left out; when none remain, a notice says so and nothing opens.
    pub(crate) fn finish_cherry_pick_review(&mut self) {
        let Some(review) = self.pending_cherry_review.as_mut() else { return };
        let Some(result) = review.task.get().cloned() else { return };
        let Some(review) = self.pending_cherry_review.take() else { return };
        self.busy = None;
        if self.repos.get(self.active).is_none_or(|repo| repo.path != review.path) {
            return;
        }
        let already = match result {
            Ok(already) => already,
            Err(error) => {
                self.notify(tr_fmt!("Could not read the commits on {branch}: {error}", branch = review.branch, error = error), true);
                return;
            }
        };
        let remaining: Vec<String> = review.commits.iter().filter(|hash| !already.contains(hash)).cloned().collect();
        let skipped = review.commits.len() - remaining.len();
        let branch = review.branch;
        if remaining.is_empty() {
            let text = if skipped == 1 {
                tr_fmt!("That commit is already on {branch}.", branch = branch)
            } else {
                tr_fmt!("All {count} commits are already on {branch}.", count = skipped, branch = branch)
            };
            self.notify(text, false);
            return;
        }
        let count = remaining.len();
        let (title, mut message) = if count == 1 {
            (tr("Cherry-pick this commit?").to_string(), tr_fmt!("It is applied to {branch} as a new commit.", branch = branch))
        } else {
            (tr_fmt!("Cherry-pick {count} commits?", count = count), tr_fmt!("They are applied to {branch} oldest first.", branch = branch))
        };
        message.push_str(&format!(" {}", tr("Conflicts stop the sequence for you to resolve or abort.")));
        if skipped > 0 {
            message.push_str(&format!(" {}", tr_fmt!("{count} of them are already on {branch}.", count = skipped, branch = branch)));
        }
        self.confirm(title, message, tr("Cherry-pick"), Pending::CherryPick { commits: remaining, branch, head: Some(review.head) });
    }

    /// Opens the cherry-pick confirmation once the checkout started by a drop has finished, if it
    /// checked out the branch. A checkout that failed leaves the branch as it was, and nothing opens.
    pub(crate) fn finish_cherry_pick_after_checkout(&mut self) {
        if self.pending_after_checkout.is_none() || self.busy.is_some() {
            return;
        }
        let Some(repo) = self.repos.get(self.active) else { return };
        if repo.loading {
            return;
        }
        let current = repo.snapshot.as_ref().map(|snapshot| snapshot.current_branch.clone());
        let same_repo = self.pending_after_checkout.as_ref().is_some_and(|pending| pending.path == repo.path);
        let Some(pending) = self.pending_after_checkout.take() else { return };
        if !same_repo || current.as_deref() != Some(pending.branch.as_str()) {
            return;
        }
        self.begin_cherry_pick_review(pending.commits);
    }

    /// A stash's row, listed above the commit it was made on: its node in the graph, `stash@{n}`,
    /// and its message, truncated as a commit's subject is. A click selects the stash as the
    /// sidebar does, so the inspector lists its files.
    fn stash_row(
        &mut self,
        ui: &mut Ui,
        row: &graph_view::StashRow,
        position: usize,
        snapshot: &Snapshot,
        graph_width: f32,
        background: Color32,
    ) {
        let c = theme::of(ui);
        let Some(stash) = snapshot.stashes.get(row.stash).cloned() else { return };
        let selected = matches!(self.repo().map(|r| &r.selection), Some(Selection::Stash { hash, .. }) if *hash == stash.hash);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {}", stash.reference, stash.message)));
        // Skipped while scrolled out of view, as commit rows are.
        if !rect.intersects(ui.clip_rect()) {
            return;
        }
        let tint = |alpha: u8| Color32::from_rgba_unmultiplied(c.stash.r(), c.stash.g(), c.stash.b(), alpha);
        let painter = ui.painter().with_clip_rect(rect);
        // Washed in the stash colour, not the base lane's, so stashes read as their own kind of row.
        let wash = if selected {
            58
        } else if response.hovered() {
            26
        } else {
            10
        };
        let band = rect.shrink2(egui::vec2(4.0, 1.0));
        if selected {
            let band = slid_selection(ui, band, position);
            ui.painter().rect_filled(band, 7.0, tint(wash));
            ui.painter().rect_stroke(band, 7.0, egui::Stroke::new(1.0, tint(130)), egui::StrokeKind::Inside);
        } else {
            painter.rect_filled(band, 7.0, tint(wash));
        }
        let layout = self.settings.history_columns.layout(rect.left(), rect.right(), graph_width);
        let cell = |span: egui::Rangef| egui::Rect::from_x_y_ranges(span, rect.y_range());
        let message_left = layout.message().min;
        painter.rect_filled(
            egui::Rect::from_min_size(egui::pos2(message_left - 4.0, rect.top()), egui::vec2(3.0, ROW_HEIGHT)),
            0.0,
            c.stash,
        );
        let graph = layout.get(Column::Graph).map(cell);
        if let Some(graph) = graph {
            // Reaching into the row below, where the line meets the base commit's node.
            let reach = graph.with_max_y(graph.bottom() + ROW_HEIGHT / 2.0);
            graph_view::paint_stash_row(&ui.painter().with_clip_rect(reach), graph, row, background, c.stash);
        }
        let y = rect.center().y;
        let small = FontId::proportional(11.5);
        // A pill tinted and outlined in the stash colour: a stash is no branch, so it is not filled
        // solid as branch labels are. A dashed line leads from it to the node, as a branch label's
        // line does.
        if let Some(refs) = layout.get(Column::Refs) {
            let refs_painter = painter.with_clip_rect(cell(refs));
            let text = truncate_to(&refs_painter, &format!("{} {}", icon::ARCHIVE_BOX, tr("Stash")), refs.span() - 22.0, small.clone());
            let galley = refs_painter.layout_no_wrap(text, small, c.stash);
            let pill = egui::Rect::from_min_size(egui::pos2(refs.min + 10.0, y - 10.0), egui::vec2(galley.size().x + 14.0, 20.0));
            refs_painter.rect_filled(pill, 10.0, tint(if ui.visuals().dark_mode { 40 } else { 30 }));
            refs_painter.rect_stroke(pill, 10.0, egui::Stroke::new(1.0, tint(170)), egui::StrokeKind::Inside);
            refs_painter.galley(egui::pos2(pill.left() + 7.0, y - galley.size().y / 2.0), galley, c.stash);
            if let Some(graph) = graph {
                let node_x = graph_view::stash_x(graph, row.lane) - graph_view::NODE_RADIUS - 4.0;
                if node_x > pill.right() + 4.0 {
                    painter.line_segment([egui::pos2(pill.right() + 2.0, y), egui::pos2(node_x, y)], egui::Stroke::new(1.5, tint(200)));
                }
            }
        }
        // The stash commit's short hash, as a commit's is shown.
        if let Some(span) = layout.get(Column::Id) {
            let id_painter = painter.with_clip_rect(cell(span));
            let font = FontId::monospace(11.5);
            id_painter.text(egui::pos2(span.min + 8.0, y), egui::Align2::LEFT_CENTER, short(&stash.hash), font, c.stash);
        }
        let body = FontId::proportional(13.5);
        let subject_rect =
            egui::Rect::from_min_max(egui::pos2(message_left + 10.0, rect.top()), egui::pos2(layout.message().max - 8.0, rect.bottom()));
        let subject_painter = painter.with_clip_rect(subject_rect);
        let shown = graph_view::stash_display_message(&stash.message);
        let message = truncate_to(&subject_painter, &shown, subject_rect.width(), body.clone());
        let drawn = text_at(&subject_painter, subject_rect.left(), y, message, body, ui.visuals().text_color());
        // A named stash's message no longer says where it was made, so the branch follows, muted.
        if let Some(branch) = graph_view::stash_branch(&stash.message) {
            let note = tr_fmt!("on {branch}", branch = branch);
            if drawn.right() + 60.0 < subject_rect.right() {
                text_at(&subject_painter, drawn.right() + 8.0, y, note, FontId::proportional(11.5), c.muted);
            }
        }
        let response = response.on_hover_text(format!("{}: {}", stash.reference, stash.message));
        if response.clicked() {
            self.select_stash(stash);
        }
    }

    pub fn commit_menu(&mut self, ui: &mut Ui, commit: &Commit, snapshot: &Snapshot, can_switch: bool) {
        let idle = self.idle();
        let on_branch = snapshot.is_on_branch();
        let clean = snapshot.status.is_empty() && snapshot.operation.is_none();
        let is_head = snapshot.head_hash.as_deref() == Some(commit.hash.as_str());
        ui.set_min_width(260.0);
        for branch in snapshot.branches.iter().filter(|b| b.tip == commit.hash && !b.is_current && !b.is_detached()) {
            if ui
                .add_enabled(
                    can_switch,
                    egui::Button::new(format!("{}  {}", icon::CHECK, tr_fmt!("Check out {branch}", branch = branch.display_name()))),
                )
                .clicked()
            {
                ui.close();
                self.checkout(branch.clone());
            }
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::FOLDERS, tr("Create worktree here…")))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::worktrees::WorktreesWindow::for_new_branch(commit.hash.clone(), commit.short_hash.clone())));
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::GIT_BRANCH, tr("Create branch here…")))).clicked() {
            ui.close();
            let source = Branch {
                name: commit.hash.clone(),
                is_current: false,
                is_remote: false,
                tip: commit.hash.clone(),
                subject: commit.subject.clone(),
                upstream: None,
            };
            self.dialog = Some(Dialog::input(
                tr("New branch"),
                &tr_fmt!("Create a branch at {hash}", hash = commit.short_hash),
                "",
                InputKind::CreateBranchFrom(source),
            ));
        }
        if ui.add_enabled(idle, egui::Button::new(format!("{}  {}", icon::TAG, tr("Create tag here…")))).clicked() {
            ui.close();
            self.dialog = Some(Dialog::new_tag(commit.hash.clone(), snapshot));
        }
        ui.separator();
        let can_rewrite = idle && on_branch && clean;
        // Cherry-picking or reverting a merge needs the parent its changes are measured against.
        let merge_parents =
            (commit.parents.len() > 1).then(|| commit.parents.iter().map(|p| (p.clone(), String::new())).collect::<Vec<_>>());
        let choose_parent = |revert: bool| Dialog::ChooseParent {
            commit: commit.hash.clone(),
            subject: commit.subject.clone(),
            parents: merge_parents.clone().unwrap_or_default(),
            selected: 0,
            revert,
            branch: snapshot.current_branch.clone(),
            head: snapshot.head_hash.clone(),
        };
        if !is_head
            && ui
                .add_enabled(can_rewrite, egui::Button::new(format!("{}  {}", icon::ARROW_BEND_DOWN_RIGHT, tr("Cherry-pick"))))
                .on_disabled_hover_text(tr("Commit or stash your changes first"))
                .clicked()
        {
            ui.close();
            if merge_parents.is_some() {
                self.dialog = Some(choose_parent(false));
                return;
            }
            self.confirm(
                tr("Cherry-pick this commit?"),
                tr_fmt!("“{subject}” is applied to {branch} as a new commit.", subject = commit.subject, branch = snapshot.current_branch),
                tr("Cherry-pick"),
                Pending::CherryPick {
                    commits: vec![commit.hash.clone()],
                    branch: snapshot.current_branch.clone(),
                    head: snapshot.head_hash.clone(),
                },
            );
        }
        if ui
            .add_enabled(can_rewrite, egui::Button::new(format!("{}  {}", icon::ARROW_U_UP_LEFT, tr("Revert"))))
            .on_disabled_hover_text(tr("Commit or stash your changes first"))
            .clicked()
        {
            ui.close();
            if merge_parents.is_some() {
                self.dialog = Some(choose_parent(true));
                return;
            }
            self.confirm(
                tr("Revert this commit?"),
                tr_fmt!(
                    "A new commit on {branch} undoes the changes from “{subject}”.",
                    branch = snapshot.current_branch,
                    subject = commit.subject
                ),
                tr("Revert"),
                Pending::Revert { commit: commit.hash.clone(), branch: snapshot.current_branch.clone(), head: snapshot.head_hash.clone() },
            );
        }
        if !is_head
            && ui
                .add_enabled(
                    idle && on_branch && snapshot.operation.is_none(),
                    egui::Button::new(format!(
                        "{}  {}",
                        icon::ARROW_ARC_LEFT,
                        tr_fmt!("Reset {branch} to here…", branch = snapshot.current_branch)
                    )),
                )
                .clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::reset::ResetWindow::new(commit.hash.clone(), commit.subject.clone(), snapshot)));
        }
        if !is_head
            && ui
                .add_enabled(can_rewrite, egui::Button::new(format!("{}  {}", icon::LIST_NUMBERS, tr("Interactive rebase from here…"))))
                .on_hover_text(tr("Reorder, edit, squash, or drop the commits after this one"))
                .clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::interactive_rebase::InteractiveRebaseWindow::new(commit.hash.clone(), snapshot)));
        }
        if !is_head {
            // Older messages are edited in the interactive rebase window, with this commit set to Reword.
            let merge = commit.parents.len() > 1;
            let reason = if merge { tr("Merge commits can't be edited here") } else { tr("Commit or stash your changes first") };
            if ui
                .add_enabled(can_rewrite && !merge, egui::Button::new(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Edit message…"))))
                .on_hover_text(tr("Rewrites this commit and the ones after it"))
                .on_disabled_hover_text(reason)
                .clicked()
            {
                ui.close();
                self.open_tool(Box::new(tools::interactive_rebase::InteractiveRebaseWindow::reword(commit, snapshot)));
            }
        }
        if !is_head {
            // Staged changes are what gets folded in, so a clean tree is not required. Unstaged edits
            // block it, since the rebase rewrites working files; untracked files do not.
            let merge = commit.parents.len() > 1;
            let has_staged = snapshot.status.iter().any(StatusEntry::is_staged);
            let has_unstaged = snapshot.status.iter().any(|entry| entry.kind != StatusKind::Untracked && entry.is_unstaged());
            let enabled = idle && on_branch && snapshot.operation.is_none() && !merge && has_staged && !has_unstaged;
            let reason = if merge {
                Some(tr("Merge commits can't be fixed up here"))
            } else if !has_staged {
                Some(tr("Stage the changes to fold into this commit first"))
            } else if has_unstaged {
                Some(tr("Stash or discard unstaged changes first"))
            } else if !on_branch {
                Some(tr("Check out a branch first"))
            } else if snapshot.operation.is_some() {
                Some(tr("Finish the current Git operation first"))
            } else {
                None
            };
            let button = ui.add_enabled(enabled, egui::Button::new(format!("{}  {}", icon::WRENCH, tr("Fix up with staged changes…"))));
            let button = match reason {
                Some(reason) => button.on_disabled_hover_text(reason),
                None => button.on_hover_text(tr("Folds the staged changes into this commit and replays the commits after it")),
            };
            if button.clicked() {
                ui.close();
                self.confirm(
                    tr_fmt!("Fix up “{subject}”?", subject = commit.subject),
                    tr_fmt!(
                        "The staged changes become part of {commit}, and the commits after it on {branch} are rewritten, so their hashes change. If they were already pushed, you'll need to force-push.",
                        commit = commit.short_hash,
                        branch = snapshot.current_branch
                    ),
                    tr("Fix up"),
                    Pending::FixupInto {
                        target: commit.hash.clone(),
                        subject: commit.subject.clone(),
                        branch: snapshot.current_branch.clone(),
                        head: snapshot.head_hash.clone(),
                    },
                );
            }
        }
        {
            // A fixup commit records the staged changes for an interactive rebase to fold in later, so
            // it needs no rebase now. HEAD qualifies too, and unstaged edits do not block it, since only
            // the index is committed. The target itself must not be a merge. The core checks that the
            // commit is on the current branch.
            let merge = commit.parents.len() > 1;
            let has_staged = snapshot.status.iter().any(StatusEntry::is_staged);
            let conflicted = snapshot.status.iter().any(|entry| entry.kind == StatusKind::Conflicted);
            let enabled = idle && !merge && has_staged && !conflicted && snapshot.operation.is_none();
            let reason = if !idle {
                Some(tr("Wait for the current Git action to finish"))
            } else if merge {
                Some(tr("Merge commits can't be fixed up here"))
            } else if !has_staged {
                Some(tr("Stage the changes to commit as a fixup first"))
            } else if conflicted {
                Some(tr("Resolve the conflicted files first"))
            } else if snapshot.operation.is_some() {
                Some(tr("Finish the current Git operation first"))
            } else {
                None
            };
            let button =
                ui.add_enabled(enabled, egui::Button::new(format!("{}  {}", icon::GIT_COMMIT, tr("Commit staged changes as fixup"))));
            let button = match reason {
                Some(reason) => button.on_disabled_hover_text(reason),
                None => button.on_hover_text(tr("Records a fixup! commit for this commit. An interactive rebase folds it in later")),
            };
            if button.clicked() {
                ui.close();
                self.commit_fixup(commit.hash.clone(), commit.subject.clone(), snapshot.current_branch.clone(), snapshot.head_hash.clone());
            }
        }
        {
            // Splitting rewrites this commit and the commits after it, so a merge cannot be split. A commit
            // that is not on the checked-out branch is refused by the core, which says why.
            let merge = commit.parents.len() > 1;
            let reason = if !idle {
                tr("Wait for the current Git action to finish")
            } else if !on_branch {
                tr("Check out a branch first")
            } else if snapshot.operation.is_some() {
                tr("Finish the current Git operation first")
            } else {
                tr("Merge commits can't be split")
            };
            let enabled = idle && on_branch && snapshot.operation.is_none() && !merge;
            let button = ui.add_enabled(enabled, egui::Button::new(format!("{}  {}", icon::SCISSORS, tr("Split commit…"))));
            let button = if enabled {
                button.on_hover_text(tr("Divides this commit into two, with a message for each"))
            } else {
                button.on_disabled_hover_text(reason)
            };
            if button.clicked() {
                ui.close();
                self.open_tool(Box::new(tools::split_commit::SplitWindow::new(&commit.hash, &commit.subject, snapshot)));
            }
        }
        if is_head
            && ui
                .add_enabled(
                    idle && on_branch && snapshot.operation.is_none(),
                    egui::Button::new(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Edit message…"))),
                )
                .clicked()
        {
            ui.close();
            if let Some(head) = snapshot.head_hash.clone() {
                let message = self
                    .repo()
                    .and_then(|r| nicegit_core::GitClient::new().commit_message(&head, &r.path).ok())
                    .unwrap_or_else(|| commit.subject.clone());
                self.dialog =
                    Some(Dialog::EditMessage { message: message.trim_end().to_string(), branch: snapshot.current_branch.clone(), head });
            }
        }
        if is_head
            && ui
                .add_enabled(
                    idle && on_branch && snapshot.operation.is_none(),
                    egui::Button::new(format!("{}  {}", icon::ARROW_COUNTER_CLOCKWISE, tr("Undo this commit…"))),
                )
                .clicked()
        {
            ui.close();
            if let Some(head) = snapshot.head_hash.clone() {
                self.confirm(
                    tr("Undo the last commit?"),
                    tr_fmt!(
                        "“{subject}” is removed from {branch}. Its changes stay staged so you can commit them again.",
                        subject = commit.subject,
                        branch = snapshot.current_branch
                    ),
                    tr("Undo commit"),
                    Pending::UndoCommit { branch: snapshot.current_branch.clone(), head },
                );
            }
        }
        ui.separator();
        if ui.button(format!("{}  {}", icon::GIT_DIFF, tr("Compare with working files"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::compare::CompareWindow::new(commit.hash.clone(), None)));
        }
        let base = self.repo().and_then(|r| r.compare_base.clone());
        match base {
            Some(base) if base != commit.hash => {
                if ui.button(format!("{}  {}", icon::ARROWS_LEFT_RIGHT, tr("Compare with marked commit"))).clicked() {
                    ui.close();
                    self.open_tool(Box::new(tools::compare::CompareWindow::new(base, Some(commit.hash.clone()))));
                    self.repos[self.active].compare_base = None;
                }
            }
            _ => {
                if ui.button(format!("{}  {}", icon::PUSH_PIN, tr("Mark for comparison"))).clicked() {
                    ui.close();
                    self.repos[self.active].compare_base = Some(commit.hash.clone());
                    self.notify(tr_fmt!("Marked {hash}. Right-click another commit to compare.", hash = commit.short_hash), false);
                }
            }
        }
        if ui.button(format!("{}  {}", icon::FILE_MAGNIFYING_GLASS, tr("Search files in this commit…"))).clicked() {
            ui.close();
            self.open_tool(Box::new(tools::content_search::ContentSearchWindow::new(Some(commit.hash.clone()))));
        }
        if snapshot.operation.is_none()
            && ui
                .add_enabled(idle && clean, egui::Button::new(format!("{}  {}", icon::BUG, tr("Start bisect: this commit is good"))))
                .clicked()
        {
            ui.close();
            self.open_tool(Box::new(tools::bisect::BisectWindow::start_from(commit.hash.clone())));
        }
        let values = crate::custom_actions::Values {
            sha: commit.hash.clone(),
            short_sha: commit.short_hash.clone(),
            branch: snapshot.current_branch.clone(),
            ..self.repository_values()
        };
        self.custom_actions_submenu(ui, crate::settings::ActionScope::Commit, &values, idle);
        ui.separator();
        ui.menu_button(format!("{}  {}", icon::COPY, tr("Copy")), |ui| {
            if ui.button(tr("Commit ID")).clicked() {
                ui.close();
                ui.ctx().copy_text(commit.hash.clone());
            }
            // The short ID the graph shows, which Git lengthens in large repositories.
            if ui.button(tr("Short commit ID")).clicked() {
                ui.close();
                ui.ctx().copy_text(commit.short_hash.clone());
            }
            if ui.button(tr("Subject")).clicked() {
                ui.close();
                ui.ctx().copy_text(commit.subject.clone());
            }
            if ui.button(tr("Message")).clicked() {
                ui.close();
                self.copy_commit_message(ui.ctx(), commit);
            }
            if ui.button(tr("Author")).clicked() {
                ui.close();
                ui.ctx().copy_text(format!("{} <{}>", commit.author_name, commit.author_email));
            }
        });
        crate::git_ext::web_open_menu(
            ui,
            tr("Open"),
            crate::git_ext::hosted_commit_links(snapshot, &commit.hash, self.settings.listed_hosts()),
            crate::git_ext::PUSHED_COMMIT_NOTE,
        );
        crate::git_ext::commit_link_menu(ui, snapshot, &commit.hash, self.settings.listed_hosts());
        if ui.button(format!("{}  {}", icon::FLOPPY_DISK, tr("Save as patch…"))).clicked() {
            ui.close();
            self.export_patch(commit);
        }
        if ui.button(format!("{}  {}", icon::FILE_ZIP, tr("Save as ZIP…"))).clicked() {
            ui.close();
            self.export_zip(commit);
        }
    }

    /// Copies a commit's full message. The inspector's details are used when they are already
    /// read for this commit; otherwise they are read in the background, and copied when they arrive.
    fn copy_commit_message(&mut self, ctx: &egui::Context, commit: &Commit) {
        let Some(repo) = self.repos.get_mut(self.active) else { return };
        let loaded = match &repo.selection {
            Selection::Commit { hash, .. } | Selection::CommitFile { hash, .. } if *hash == commit.hash => {
                repo.details.as_mut().and_then(|task| task.get())
            }
            _ => None,
        };
        if let Some(Ok(details)) = loaded {
            ctx.copy_text(details.message.clone());
            self.notify(tr("Copied the commit message."), false);
            return;
        }
        let (path, hash) = (repo.path.clone(), commit.hash.clone());
        repo.message_copy = Some(Task::spawn(ctx, move || GitClient::new().commit_details(&hash, &path)));
    }

    fn export_zip(&mut self, commit: &Commit) {
        let Some(repo) = self.repo() else { return };
        let repo_path = repo.path.clone();
        let prefix = tools::archive::archive_prefix(&repo_path, &commit.short_hash);
        let name = format!("{prefix}.zip");
        if let Some(file) = crate::file_dialog::save_file(tr("Save as ZIP"), &name) {
            self.open_tool(Box::new(tools::archive::SaveZipWindow::new(repo_path, commit.hash.clone(), prefix, file)));
        }
    }

    fn export_patch(&mut self, commit: &Commit) {
        let Some(repo) = self.repo() else { return };
        let name = format!("{}.patch", commit.short_hash);
        if let Some(file) = crate::file_dialog::save_file(tr("Save as patch"), &name) {
            match nicegit_core::GitClient::new().export_commit_patch(&commit.hash, &repo.path) {
                Ok(patch) => match std::fs::write(&file, patch) {
                    Ok(()) => self.notify(tr_fmt!("Saved {file}.", file = file.display()), false),
                    Err(error) => self.notify(error.to_string(), true),
                },
                Err(error) => self.notify(error.to_string(), true),
            }
        }
    }
}

/// Shortens `text` with an ellipsis so it fits in `width` points.
/// Where the selection band of the row at `position` is drawn this frame: moving from the row
/// that was selected before, so a new selection slides into place. A jump of more than a screen
/// of rows, or reduced motion, puts it there at once.
fn slid_selection(ui: &Ui, band: egui::Rect, position: usize) -> egui::Rect {
    let id = egui::Id::unique("history selection slide");
    let target = position as f32;
    let time = ui.style().animation_time * 1.7;
    let mut shown = ui.ctx().animate_value_with_time(id, target, time);
    if (shown - target).abs() > 12.0 {
        shown = ui.ctx().animate_value_with_time(id, target, 0.0);
    }
    band.translate(egui::vec2(0.0, (shown - target) * ROW_HEIGHT))
}

fn truncate_to(painter: &egui::Painter, text: &str, width: f32, font: FontId) -> String {
    let fits = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x <= width;
    if fits(text) {
        return text.to_string();
    }
    // Width grows with length, so a binary search finds the longest prefix that fits in a
    // handful of layouts rather than one per character.
    let chars: Vec<char> = text.chars().collect();
    let with_ellipsis = |end: usize| chars[..end].iter().collect::<String>().trim_end().to_string() + "…";
    let (mut low, mut high) = (0, chars.len() - 1);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(&with_ellipsis(middle)) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    if low == 0 {
        "…".into()
    } else {
        with_ellipsis(low)
    }
}

/// An opaque, darker version of `color`, so white label text stays readable on it.
fn shade(color: Color32, factor: f32) -> Color32 {
    let scale = |v: u8| (v as f32 * factor).round() as u8;
    Color32::from_rgb(scale(color.r()), scale(color.g()), scale(color.b()))
}

/// Shortens long branch names in the middle, so both the prefix and the distinctive end show.
pub(crate) fn middle_ellipsis(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let head = max / 2;
    let tail = max - head - 1;
    format!("{}…{}", chars[..head].iter().collect::<String>(), chars[chars.len() - tail..].iter().collect::<String>())
}

/// How tall the fade at the bottom of the history is.
const FADE_HEIGHT: f32 = 20.0;

/// Whether rows continue below the visible part of the history.
fn more_below(offset: f32, visible_height: f32, content_height: f32) -> bool {
    offset + visible_height < content_height - 0.5
}

/// Fades the bottom edge of `rect` into `background`.
fn paint_fade(painter: &egui::Painter, rect: egui::Rect, background: Color32) {
    let top = (rect.bottom() - FADE_HEIGHT).max(rect.top());
    let clear = background.gamma_multiply(0.0);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(egui::pos2(rect.left(), top), clear);
    mesh.colored_vertex(egui::pos2(rect.right(), top), clear);
    mesh.colored_vertex(egui::pos2(rect.left(), rect.bottom()), background);
    mesh.colored_vertex(egui::pos2(rect.right(), rect.bottom()), background);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use nicegit_core::Worktree;

    #[test]
    fn a_coding_agents_branch_leads_with_a_robot_and_shows_its_work() {
        let commit = Commit {
            hash: "abc1234".into(),
            short_hash: "abc1234".into(),
            parents: Vec::new(),
            refs: vec!["agent-fix".into()],
            subject: "Work".into(),
            author_name: String::new(),
            author_email: String::new(),
            relative_date: String::new(),
            commit_time: None,
        };
        let path = "/repo/.claude/worktrees/agent-fix";
        let snapshot = Snapshot {
            root_path: "/repo".into(),
            current_branch: "main".into(),
            branches: vec![Branch {
                name: "agent-fix".into(),
                is_current: false,
                is_remote: false,
                tip: "abc1234".into(),
                subject: "Work".into(),
                upstream: None,
            }],
            worktrees: vec![
                Worktree { path: "/repo".into(), branch: Some("main".into()), head: Some("1111111".into()), ..Default::default() },
                Worktree { path: path.into(), branch: Some("agent-fix".into()), head: Some("abc1234".into()), ..Default::default() },
            ],
            ..Default::default()
        };
        let summaries = [nicegit_core::WorktreeSummary { path: path.into(), changed_paths: 3, ..Default::default() }];
        let others = OtherCheckouts::with_status(&snapshot, &summaries);
        let agent = others.agents.get(path).copied().expect("the agent's worktree");
        assert_eq!(agent.name, "Claude");
        assert!(agent.working(), "three changed files are live work");
        let found = labels(&commit, &snapshot, &[], LabelShow { remote: true, tags: true }, &others);
        let label = found.iter().find(|label| label.text == "agent-fix").expect("the agent's branch label");
        assert!(label_icons(label, &others).0.starts_with(icon::ROBOT));
        // Before its status is read, the agent's worktree is not shown as working.
        assert!(!OtherCheckouts::of(&snapshot).agents[path].working());
    }

    #[test]
    fn a_detached_head_in_another_worktree_is_labelled_by_its_folder() {
        let commit = Commit {
            hash: "abc1234".into(),
            short_hash: "abc1234".into(),
            parents: Vec::new(),
            refs: vec!["feature".into()],
            subject: "Work".into(),
            author_name: String::new(),
            author_email: String::new(),
            relative_date: String::new(),
            commit_time: None,
        };
        let branch = |name: &str| Branch {
            name: name.into(),
            is_current: false,
            is_remote: false,
            tip: "abc1234".into(),
            subject: "Work".into(),
            upstream: None,
        };
        let snapshot = Snapshot {
            root_path: "/repo".into(),
            current_branch: "main".into(),
            branches: vec![branch("feature")],
            worktrees: vec![
                Worktree { path: "/repo".into(), branch: Some("main".into()), head: Some("1111111".into()), ..Default::default() },
                Worktree { path: "/work/side".into(), head: Some("abc1234".into()), is_detached: true, ..Default::default() },
                Worktree {
                    path: "/work/feature".into(),
                    branch: Some("feature".into()),
                    head: Some("abc1234".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let others = OtherCheckouts::of(&snapshot);
        let show = LabelShow { remote: true, tags: true };
        let found = labels(&commit, &snapshot, &[], show, &others);

        let detached = found.iter().find(|label| label.kind == LabelKind::Worktree).expect("the detached worktree's label");
        assert_eq!(detached.text, "side");
        assert_eq!(detached.checked_out.as_deref(), Some("/work/side"));
        assert_eq!(label_icons(detached, &others), (format!("{} ", icon::FOLDERS), String::new()));

        let local = found.iter().find(|label| label.text == "feature").expect("the branch label");
        assert_eq!(local.checked_out.as_deref(), Some("/work/feature"), "the branch names the worktree that has it");
        assert!(label_icons(local, &others).0.starts_with(icon::FOLDERS), "a branch checked out elsewhere leads with the folder");
    }

    #[test]
    fn the_fade_shows_only_while_rows_continue_below() {
        assert!(more_below(0.0, 300.0, 340.0), "a row cut by the bottom edge");
        assert!(!more_below(40.0, 300.0, 340.0), "scrolled to the end");
        assert!(!more_below(0.0, 300.0, 200.0), "every row fits");
    }
}
