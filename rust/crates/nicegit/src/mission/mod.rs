//! Mission Control uses loaded, trusted tabs as its source of truth. Long reads
//! are scoped to a checkout, while queued work can continue across tab changes.
mod extra;
mod fleet;
mod inspect;
mod jobs;
mod plan;
mod programs;
use crate::{
    app::NiceGitApp,
    theme,
    tools::{self, widgets, Task},
    ui,
};
use egui::{Context, RichText, Ui};
use egui_phosphor::regular as icon;
use jobs::{Live, Run, Running};
use nicegit_core::{agents::AgentKind, mission as core, GitClient, Snapshot, StatusKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
/// The ID for a new run: one past the newest run, and never before the current time in milliseconds.
fn next_id(b: &Book) -> u64 {
    let stamp = now() * 1000;
    b.runs.iter().map(|r| r.id).max().map_or(stamp, |max| (max + 1).max(stamp))
}
/// Finished runs kept in history. Older ones are dropped, but never a queued or running run, a
/// pinned run, or a run that a queued run waits for.
const HISTORY_LIMIT: usize = 100;
fn trim_history(b: &mut Book) {
    let finished = |r: &Run| !matches!(r.state.as_str(), "Queued" | "Running");
    while b.runs.iter().filter(|r| finished(r)).count() > HISTORY_LIMIT {
        let needed: BTreeSet<u64> = b.runs.iter().filter(|r| r.state == "Queued").filter_map(|r| r.depends).collect();
        let Some(index) = b.runs.iter().position(|r| finished(r) && !needed.contains(&r.id) && !b.pins.contains(&format!("run:{}", r.id)))
        else {
            break;
        };
        b.runs.remove(index);
    }
}
fn short(s: &str) -> &str {
    s.get(..8).unwrap_or(s)
}
fn line(ui: &mut Ui, text: impl Into<String>) {
    let text = text.into();
    ui.add(egui::Label::new(&text).truncate()).on_hover_text(text);
}
fn help(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).color(ui::reading_colors(ui).muted).size(13.5));
}
fn title(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(theme::strong(21.)));
}
fn pad(ui: &mut Ui) {
    ui.add_space(4.);
    ui.separator();
    ui.add_space(4.);
}
fn badge(ui: &mut Ui, text: &str, good: bool) {
    let c = theme::of(ui);
    ui.label(RichText::new(text).color(if good { c.accent } else { c.warning }).strong());
}
fn code(ui: &mut Ui, text: &str) {
    egui::ScrollArea::both().id_salt(ui.next_auto_id()).max_height(230.).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true).extend());
    });
}
fn edit(ui: &mut Ui, value: &mut String, name: &str, width: f32) -> egui::Response {
    let r = ui.add(egui::TextEdit::singleline(value).desired_width(width).hint_text(name));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, name));
    r
}
fn note(ui: &mut Ui, value: &mut String, name: &str, rows: usize) {
    let r = ui.add(
        egui::TextEdit::multiline(value)
            .desired_width(f32::INFINITY)
            .desired_rows(rows)
            .hint_text(name)
            .margin(egui::Margin::symmetric(9, 7)),
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, name));
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    runs: Vec<Run>,
    pins: BTreeSet<String>,
    reviews: BTreeMap<String, String>,
    notes: BTreeMap<String, String>,
    plans: BTreeMap<String, inspect::Plan>,
    env: BTreeMap<String, extra::Environment>,
    events: Vec<String>,
    guided: bool,
    seen: usize,
}
impl Book {
    pub fn guided(&self) -> bool {
        self.guided
    }
    pub fn unread(&self) -> usize {
        self.seen
    }
    fn announce(&mut self, msg: String) {
        let stamp = nicegit_core::snapshots::iso_time(now() * 1000);
        self.events.insert(0, format!("{stamp}   {msg}"));
        self.events.truncate(150);
        self.seen = self.seen.saturating_add(1);
    }
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Page {
    #[default]
    Dashboard,
    Queue,
    History,
    Merge,
    Timeline,
    Review,
    Composer,
    Health,
    Environment,
    Release,
    Guide,
    Inbox,
    Connect,
}
fn pages() -> [(Page, &'static str, &'static str); 13] {
    [
        (Page::Dashboard, icon::LAYOUT, crate::i18n::tr("Overview")),
        (Page::Queue, icon::ROBOT, crate::i18n::tr("Agent queue")),
        (Page::History, icon::CHATS, crate::i18n::tr("Sessions")),
        (Page::Inbox, icon::BELL, crate::i18n::tr("Notifications")),
        (Page::Merge, icon::GIT_MERGE, crate::i18n::tr("Simulate merge")),
        (Page::Timeline, icon::CLOCK_COUNTER_CLOCKWISE, crate::i18n::tr("Time Machine")),
        (Page::Review, icon::EYE, crate::i18n::tr("Review")),
        (Page::Composer, icon::GIT_COMMIT, crate::i18n::tr("Commit plan")),
        (Page::Health, icon::CHART_BAR, crate::i18n::tr("Health")),
        (Page::Environment, icon::TERMINAL_WINDOW, crate::i18n::tr("Environment")),
        (Page::Release, icon::TAG, crate::i18n::tr("Release")),
        (Page::Guide, icon::BOOK_OPEN, crate::i18n::tr("Git guide")),
        (Page::Connect, icon::PLUG, crate::i18n::tr("MCP server")),
    ]
}

#[derive(Default)]
pub struct Mission {
    pub open: bool,
    page: Page,
    previous: Option<Page>,
    scope: String,
    picked: BTreeSet<String>,
    running: BTreeMap<u64, Running>,
    auto: BTreeSet<u64>,
    fleet: fleet::Fleet,
    inspect: inspect::Inspect,
    plan: plan::Planner,
    extra: extra::Extra,
    programs: programs::Lookup,
    initialised: bool,
    notice: String,
    alerts: BTreeSet<String>,
    last_poll: Option<std::time::Instant>,
}
impl NiceGitApp {
    pub(crate) fn mission_ui(&mut self, ctx: &Context) {
        let mut m = std::mem::take(&mut self.mission);
        let mut book = std::mem::take(&mut self.settings.mission);
        if !m.initialised {
            m.initialised = true;
            for r in &mut book.runs {
                if r.state == "Running" {
                    r.state = "Interrupted".into();
                }
            }
            if !cfg!(test) && std::env::var_os("NICEGIT_MISSION").is_some() {
                m.open = true;
            }
        }
        m.poll(ctx, self, &mut book);
        if m.open {
            if let Some(snapshot) = self.repos.get(self.active).and_then(|r| r.snapshot.clone()) {
                let scope = format!("{}\0{}", snapshot.root_path, snapshot.current_branch);
                if scope != m.scope {
                    m.scope = scope;
                    m.inspect = Default::default();
                    m.plan = Default::default();
                    m.extra.reset();
                    m.notice.clear();
                }
                m.window(ctx, self, &mut book, &snapshot);
            }
        }
        self.mission = m;
        self.settings.mission = book;
    }
}
impl Mission {
    pub(crate) fn guide_page(&mut self) {
        self.open = true;
        self.page = Page::Guide;
    }
    fn window(&mut self, ctx: &Context, app: &mut NiceGitApp, book: &mut Book, s: &Snapshot) {
        let mut visible = true;
        let area = ctx.content_rect();
        let size = (area.size() - egui::vec2(36., 54.)).min(egui::vec2(932., 560.));
        let id = egui::Id::unique("mission control");
        ctx.layer_painter(egui::LayerId::background()).rect_filled(area, 0., egui::Color32::from_black_alpha(78));
        egui::Window::new("Mission Control")
            .id(id)
            .frame(ui::windows::frame(ctx))
            .open(&mut visible)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(area.center())
            .fixed_size(size)
            .collapsible(false)
            .show(ctx, |ui| {
                ui::reading_style(ui);
                let c = ui::reading_colors(ui);
                let height = (size.y - 124.).max(210.);
                let width = ui.available_width();
                let compact = width < 725.;
                ui.horizontal_top(|ui| {
                    let mut go = self.page;
                    let mut nav = |ui: &mut Ui| {
                        ui.set_width(if compact { 46. } else { 188. });
                        ui.spacing_mut().item_spacing.y = 3.;
                        let primary = [Page::Dashboard, Page::Queue, Page::Review, Page::Timeline, Page::Guide];
                        let items = pages();
                        for page in primary {
                            let (_, glyph, label) = items.iter().copied().find(|v| v.0 == page).unwrap();
                            let clicked = if compact {
                                let btn = ui.selectable_label(page == self.page, RichText::new(glyph).size(17.)).on_hover_text(label);
                                widgets::name_icon(&btn, label);
                                btn.clicked()
                            } else {
                                ui::section_button(ui, glyph, label, page == self.page, 188.).clicked()
                            };
                            if clicked {
                                go = page;
                            }
                        }
                        pad(ui);
                        let label = crate::i18n::tr("More tools");
                        let menu = ui.menu_button(
                            if compact {
                                icon::DOTS_THREE.to_owned()
                            } else {
                                format!("{}   {label}   {}", icon::DOTS_THREE, icon::CARET_DOWN)
                            },
                            |ui| {
                                ui.set_min_width(196.);
                                for (page, glyph, label) in items {
                                    if primary.contains(&page) || page == Page::Inbox {
                                        continue;
                                    }
                                    if page == Page::Health {
                                        ui.separator();
                                    }
                                    if ui::section_button(ui, glyph, label, page == self.page, 196.).clicked() {
                                        ui.close();
                                        go = page;
                                    }
                                }
                            },
                        );
                        widgets::name_icon(&menu.response, label);
                        let mut label = crate::i18n::tr("Notifications").to_string();
                        if book.seen > 0 {
                            label.push_str(&format!(" · {}", book.seen));
                        }
                        if compact {
                            let btn = ui.selectable_label(self.page == Page::Inbox, icon::BELL).on_hover_text(&label);
                            widgets::name_icon(&btn, &label);
                            if btn.clicked() {
                                go = Page::Inbox;
                            }
                        } else if ui::section_button(ui, icon::BELL, &label, self.page == Page::Inbox, 188.).clicked() {
                            go = Page::Inbox;
                        }
                    };
                    egui::ScrollArea::vertical()
                        .id_salt("mission nav")
                        .max_height(height)
                        .max_width(if compact { 46. } else { 188. })
                        .show(ui, |ui| ui.vertical(&mut nav));
                    let (rule, _) = ui.allocate_exact_size(egui::vec2(9., 0.), egui::Sense::hover());
                    ui.painter().vline(rule.center().x, rule.top()..=rule.top() + height, egui::Stroke::new(1., c.border));
                    self.page = go;
                    let changed = self.previous != Some(self.page);
                    self.previous = Some(self.page);
                    egui::ScrollArea::vertical()
                        .id_salt(("mission page", self.page as u8, &self.scope))
                        .max_height(height)
                        .min_scrolled_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 14.).max(220.));
                                ui.spacing_mut().item_spacing.y = 7.;
                                match self.page {
                                    Page::Dashboard => self.dashboard(ui, app, book, s),
                                    Page::Queue => self.queue(ui, app, book, s),
                                    Page::History => self.history(ui, app, book, s),
                                    Page::Inbox => self.inbox(ui, book),
                                    Page::Merge => self.simulation(ui, app, book, s),
                                    Page::Timeline => self.timeline(ui, app, book, s, changed),
                                    Page::Review | Page::Composer => self.review(ui, app, book, s, changed),
                                    Page::Health => self.health(ui, s, changed),
                                    Page::Environment => self.environment(ui, app, book, s),
                                    Page::Release => self.release(ui, app, s),
                                    Page::Guide => self.guide(ui, app, book, s),
                                    Page::Connect => self.connect(ui, s),
                                }
                            });
                        });
                });
                if self.page == Page::Dashboard && self.notice.is_empty() {
                    return;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::GIT_BRANCH).color(c.accent));
                    let status = if self.notice.is_empty() {
                        format!("{}    /    {}    ·    {}", s.name, s.current_branch, short(s.head_hash.as_deref().unwrap_or("—")))
                    } else {
                        self.notice.clone()
                    };
                    ui.add_sized(
                        [(ui.available_width() - 135.).max(50.), 27.],
                        egui::Label::new(RichText::new(&status).color(c.muted)).truncate(),
                    )
                    .on_hover_text(status);
                    if ui.button(crate::i18n::tr("Ask AI")).clicked() {
                        app.ask_about(String::new());
                        self.open = false;
                    }
                });
            });
        widgets::name_window_title(ctx, id, "Mission Control");
        self.open &= visible;
    }

    fn poll(&mut self, ctx: &Context, app: &mut NiceGitApp, book: &mut Book) {
        self.programs.poll();
        self.poll_jobs(ctx, app, book);
        self.extra.poll(ctx, app, book);
        if self.last_poll.is_some_and(|p| p.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.last_poll = Some(std::time::Instant::now());
        let mut alerts = BTreeSet::new();
        for repo in &app.repos {
            let Some(s) = &repo.snapshot else { continue };
            if s.behind.unwrap_or_default() > 0 {
                alerts.insert(format!("{} / {} · {} incoming commits", s.name, s.current_branch, s.behind.unwrap()));
            }
            // Compare active worktree paths only within the same repository.
            let mut touched = BTreeMap::<String, BTreeSet<String>>::new();
            for w in s.worktrees.iter().filter(|w| w.agent().is_some()) {
                if let Some(summary) = repo.worktree_summaries.iter().find(|v| v.path == w.path && v.error.is_none()) {
                    for entry in nicegit_core::parsers::parse_status_with_checkout(&summary.status_fingerprint).entries {
                        touched.entry(entry.path).or_default().insert(w.folder_name());
                    }
                }
            }
            for (path, names) in touched.into_iter().filter(|(_, v)| v.len() > 1).take(12) {
                alerts.insert(format!("{} · overlapping edits in {path} · {}", s.name, names.into_iter().collect::<Vec<_>>().join(", ")));
            }
            if let Some(problem) = &repo.fetch_problem {
                alerts.insert(format!("{} · {problem}", s.name));
            }
            if let Some(op) = s.operation {
                alerts.insert(format!("{} · {:?} in progress", s.name, op));
            }
            if let Some(Some(requests)) = repo.open_requests.as_ref().and_then(|r| r.peek()) {
                for check in requests.checks.values() {
                    if check.requested > 0 || check.decision == Some(nicegit_core::github::ReviewDecision::ReviewRequired) {
                        alerts.insert(format!("{} #{} · review requested · {}", s.name, check.number, check.title));
                    }
                    if check.decision == Some(nicegit_core::github::ReviewDecision::ChangesRequested) {
                        alerts.insert(format!("{} #{} · changes requested · {}", s.name, check.number, check.title));
                    }
                    let checks = &check.checks;
                    if checks.failed == 0
                        && checks.pending == 0
                        && checks.passed > 0
                        && !check.is_draft
                        && check.decision == Some(nicegit_core::github::ReviewDecision::Approved)
                    {
                        alerts.insert(format!("{} #{} · approved, checks passed · {}", s.name, check.number, check.title));
                    } else if checks.failed > 0 {
                        alerts.insert(format!("{} #{} · {} failed checks · {}", s.name, check.number, checks.failed, check.title));
                    } else if checks.passed > 0 && checks.pending == 0 && !check.is_draft {
                        alerts.insert(format!("{} #{} · checks passed · {}", s.name, check.number, check.title));
                    }
                }
            }
        }
        for msg in alerts.difference(&self.alerts) {
            if !book.events.iter().take(25).any(|e| e.ends_with(msg)) {
                book.announce(msg.clone());
            }
        }
        self.alerts = alerts;
    }
    fn inbox(&mut self, ui: &mut Ui, b: &mut Book) {
        title(ui, crate::i18n::tr("Notifications"));
        b.seen = 0;
        help(ui, "Open repository alerts and task results. Times are UTC.");
        pad(ui);
        if b.events.is_empty() {
            help(ui, "No events yet. Checks, incoming commits and completed tasks will appear here.")
        }
        for event in &b.events {
            ui.label(event);
            ui.separator();
        }
    }
}

#[cfg(test)]
impl Book {
    /// Two finished runs, one with changes and one without, for the design review.
    pub(crate) fn seed_for_test(&mut self, root: &str, head: &str) {
        let run = |id: u64, agent: &str, task: &str| Run {
            id,
            root: root.into(),
            branch: "main".into(),
            head: head.into(),
            result_head: head.into(),
            agent: agent.into(),
            task: task.into(),
            state: "Done".into(),
            input: Some(48_210),
            cached: Some(41_800),
            output_tokens: Some(1_930),
            ..Default::default()
        };
        self.runs = vec![
            Run { no_changes: true, ..run(1, "codex", "Check whether the parser handles empty files") },
            Run {
                files: 3,
                added: 84,
                removed: 12,
                denied: vec!["Bash".into()],
                cost: Some(0.0421),
                output: "Added the empty state and a test for it.".into(),
                ..run(2, "claude", "Add an empty state to the search results")
            },
        ];
    }
}

#[cfg(test)]
impl Mission {
    pub(crate) fn show_for_test(&mut self, i: usize) {
        self.page = pages()[i].0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_tests::*;
    use egui_kittest::kittest::Queryable;
    #[test]
    fn mission_overview_lists_open_repositories_and_queue_never_starts_by_default() {
        let first = repository();
        let second = repository();
        let mut h = open(first.path());
        loaded(&mut h);
        h.state_mut().open(second.path().into());
        loaded(&mut h);
        h.get_by_label_contains("Mission Control").click();
        wait(&mut h, "both tabs", |h| has_label(h, "Other repositories"));
        assert!(has_label(&h, &folder_name(first.path())));
        assert!(!has_label(&h, "Fetch selected"));
        assert!(!has_label(&h, "MCP server"));
        h.get_by_label("Manage").click();
        settle(&mut h);
        assert!(has_label(&h, "Fetch selected"));
        h.get_by_label("Finish").click();
        settle(&mut h);
        assert!(!has_label(&h, "Fetch selected"));
        h.get_by_label("New task…").click();
        settle(&mut h);
        let input = h.get_by_role_and_label(egui::accesskit::Role::MultilineTextInput, "Describe the task");
        input.focus();
        h.step();
        h.event(egui::Event::Text("Review the search panel".into()));
        settle(&mut h);
        h.get_by_label("Queue task").click();
        settle(&mut h);
        assert_eq!(h.state().settings.mission.runs.len(), 1);
        let r = &h.state().settings.mission.runs[0];
        assert_eq!(r.state, "Queued");
        assert!(!Path::new(&r.folder).exists());
        assert!(h.state().mission.auto.is_empty());
        assert!(h.state().mission.running.is_empty());
    }
    #[test]
    fn secondary_tools_remain_reachable_from_the_short_menu() {
        let repo = repository();
        let mut h = open(repo.path());
        loaded(&mut h);
        h.state_mut().mission.open = true;
        settle(&mut h);
        assert!(!has_label(&h, "Simulate merge"));
        h.get_by_label("More tools").click();
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Simulate merge").click();
        settle(&mut h);
        assert!(has_label(&h, "Merge simulator"));
        assert!(!has_label(&h, "MCP server"));
    }

    #[test]
    fn unfinished_tasks_cannot_unblock_dependants() {
        let mut parent = Run { id: 1, root: "a".into(), ..Default::default() };
        let child = Run { root: "a".into(), depends: Some(1), state: "Queued".into(), ..Default::default() };
        for state in ["Queued", "Failed", "Interrupted", "Running", "Cancelled"] {
            parent.state = state.into();
            assert!(!child.ready(&[parent.clone()]));
        }
        parent.state = "Done".into();
        assert!(child.ready(&[parent.clone()]));
        parent.root = "b".into();
        assert!(!child.ready(&[parent]));
    }
    #[test]
    fn review_and_guide_are_available_in_the_compact_window() {
        let repo = repository();
        std::fs::write(repo.path().join("notes.txt"), "Changed again\n").unwrap();
        let mut h = open(repo.path());
        loaded(&mut h);
        h.set_size(egui::vec2(900., 640.));
        h.state_mut().mission.open = true;
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Review").click();
        wait(&mut h, "review results", |h| has_label(h, "0 of 1 reviewed"));
        let guide = h.get_by_role_and_label(egui::accesskit::Role::Button, "Git guide");
        guide.scroll_to_me();
        h.run_steps(8);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Git guide").click();
        settle(&mut h);
        h.get_by_label_contains("Guided mode").click();
        settle(&mut h);
        assert!(h.state().settings.mission.guided);
        assert!(has_label(&h, "What next?"));
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::ui_tests::*;
    use egui_kittest::kittest::Queryable;

    fn finished(id: u64) -> Run {
        Run { id, state: "Done".into(), task: format!("Task {id}"), ..Default::default() }
    }

    #[test]
    fn new_run_ids_follow_the_newest_run_and_the_clock() {
        let mut book = Book::default();
        let stamp = now() * 1000;
        assert!(next_id(&book) >= stamp);
        book.runs.push(Run { id: stamp + 50, ..Default::default() });
        assert_eq!(next_id(&book), stamp + 51);
        book.runs.push(Run { id: 3, ..Default::default() });
        assert_eq!(next_id(&book), stamp + 51, "an older record must not lower the next ID");
    }

    #[test]
    fn history_keeps_the_newest_hundred_finished_runs() {
        let mut book = Book { runs: (1..=105).map(finished).collect(), ..Default::default() };
        trim_history(&mut book);
        assert_eq!(book.runs.len(), 100);
        assert_eq!(book.runs.first().map(|r| r.id), Some(6));
    }

    #[test]
    fn history_never_drops_pinned_queued_or_depended_on_runs() {
        let mut book = Book { runs: (1..=100).map(finished).collect(), ..Default::default() };
        book.pins.insert("run:1".into());
        book.runs[1].id = 2;
        book.runs.push(Run { id: 500, state: "Queued".into(), depends: Some(2), ..Default::default() });
        book.runs.push(Run { id: 501, state: "Running".into(), ..Default::default() });
        book.runs.push(finished(502));
        trim_history(&mut book);
        let ids: Vec<u64> = book.runs.iter().map(|r| r.id).collect();
        assert!(ids.contains(&1), "pinned run kept");
        assert!(ids.contains(&2), "run needed by a queued run kept");
        assert!(ids.contains(&500) && ids.contains(&501), "queued and running kept");
        assert_eq!(book.runs.iter().filter(|r| r.state == "Done").count(), 100);
        assert!(!ids.contains(&3), "the oldest unprotected run goes first");
    }

    #[test]
    fn sessions_show_no_changes_and_delete_only_after_a_second_click() {
        let repo = repository();
        let mut h = open(repo.path());
        loaded(&mut h);
        let root = repo.path().display().to_string();
        let head = git(repo.path(), &["rev-parse", "HEAD"]);
        let branch = git(repo.path(), &["branch", "--show-current"]);
        h.state_mut().settings.mission.runs = vec![Run {
            id: 7,
            root,
            branch,
            head: head.clone(),
            result_head: head,
            folder: "/definitely/not/a/worktree".into(),
            agent: "claude".into(),
            task: "Tidy the README".into(),
            state: "Done".into(),
            no_changes: true,
            ..Default::default()
        }];
        h.state_mut().mission.open = true;
        h.state_mut().mission.show_for_test(2);
        settle(&mut h);
        assert!(has_label(&h, "No changes"));
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Delete from history…").click();
        settle(&mut h);
        assert_eq!(h.state().settings.mission.runs.len(), 1, "the first press only asks");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Delete").click();
        settle(&mut h);
        assert!(h.state().settings.mission.runs.is_empty());
    }

    #[test]
    fn sessions_show_file_counts_and_denied_tools() {
        let repo = repository();
        let mut h = open(repo.path());
        loaded(&mut h);
        let root = repo.path().display().to_string();
        let head = git(repo.path(), &["rev-parse", "HEAD"]);
        let branch = git(repo.path(), &["branch", "--show-current"]);
        h.state_mut().settings.mission.runs = vec![Run {
            id: 8,
            root,
            branch,
            head: head.clone(),
            result_head: head,
            folder: "/definitely/not/a/worktree".into(),
            agent: "claude".into(),
            task: "Add a test".into(),
            state: "Done".into(),
            files: 2,
            added: 2,
            removed: 1,
            denied: vec!["Bash".into()],
            input: Some(5103),
            cached: Some(5000),
            output_tokens: Some(20),
            ..Default::default()
        }];
        h.state_mut().mission.open = true;
        h.state_mut().mission.show_for_test(2);
        settle(&mut h);
        assert!(has_label(&h, "Files changed: 2 · +2 −1"));
        assert!(has_label(&h, "Not allowed to use: Bash"));
        assert!(has_label(&h, "5103 in (5000 cached) · 20 out"));
    }
}
