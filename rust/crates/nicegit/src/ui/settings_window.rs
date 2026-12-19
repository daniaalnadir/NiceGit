use egui::RichText;
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::i18n::{tr, tr_fmt};
use crate::issue_links::{check_rule, IssueLinkRule};
use crate::settings::Language;
use crate::theme::{self, Appearance, GraphPalette};
use crate::tools::widgets;

/// The parts of Settings listed down its left side, in the order they appear.
fn settings_pages() -> [&'static str; 8] {
    [
        tr("General"),
        tr("Appearance"),
        tr("Diffs"),
        tr("Committing"),
        tr("Repository"),
        tr("Integrations"),
        tr("Layout"),
        tr("Accessibility"),
    ]
}

/// Where the settings list asks to scroll to, and the top of each part on screen last frame.
fn jump_id() -> egui::Id {
    egui::Id::unique("settings jump")
}

fn tops_id() -> egui::Id {
    egui::Id::unique("settings part tops")
}

/// Marks where part `index` of Settings starts: scrolls there when the list asked for it, and
/// notes where it is so the list can show which part is in view.
fn settings_anchor(ui: &mut egui::Ui, index: usize) {
    if index > 0 {
        ui.add_space(5.);
        ui.separator();
        ui.add_space(5.);
    }
    let marker = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(1.0, 1.0));
    if ui.data(|data| data.get_temp::<usize>(jump_id())) == Some(index) {
        ui.scroll_to_rect(marker, Some(egui::Align::TOP));
        ui.data_mut(|data| data.remove::<usize>(jump_id()));
    }
    ui.data_mut(|data| {
        let tops = data.get_temp_mut_or_default::<Vec<f32>>(tops_id());
        tops.resize(settings_pages().len(), f32::INFINITY);
        tops[index] = marker.top();
    });
}

/// The list of Settings' parts: a click scrolls to one, and the part in view is highlighted.
/// The width of the list of sections on the left of Settings.
pub(super) const NAV_WIDTH: f32 = 182.0;
/// The size of a theme tile, and the gap between tiles.
const TILE_SIZE: egui::Vec2 = egui::vec2(88.0, 80.0);
const TILE_GAP: f32 = 8.0;
/// Allow breathing room around the navigation rule, theme tiles and scroll bar.
pub(super) const SETTINGS_WIDTH: f32 =
    NAV_WIDTH + 74.0 + TILE_SIZE.x * theme::ColorTheme::ALL.len() as f32 + TILE_GAP * (theme::ColorTheme::ALL.len() - 1) as f32;

fn settings_nav(ui: &mut egui::Ui, viewport: egui::Rect) {
    let tops: Vec<f32> = ui.data(|data| data.get_temp(tops_id())).unwrap_or_default();
    // The part in view is the last whose heading is above the upper third of the settings.
    let line = viewport.top() + viewport.height() / 3.0;
    let current = tops.iter().rposition(|&top| top <= line).unwrap_or(0);
    ui.vertical(|ui| {
        ui.set_width(NAV_WIDTH);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_space(2.0);
        let icons = [icon::GEAR_SIX, icon::PALETTE, icon::GIT_DIFF, icon::GIT_COMMIT, icon::FOLDER, icon::PLUG, icon::LAYOUT, icon::EYE];
        for (index, page) in settings_pages().into_iter().enumerate() {
            let selected = index == current;
            if super::section_button(ui, icons[index], page, selected, NAV_WIDTH).clicked() {
                ui.data_mut(|data| data.insert_temp(jump_id(), index));
            }
        }
    });
}

/// The name a Language choice shows in the menu. Native names are never translated; the System
/// choice names the language it resolves to.
fn language_name(language: Language) -> String {
    match language {
        Language::System => tr_fmt!("System ({language})", language = language.resolve().native_name()),
        other => other.resolve().native_name().to_string(),
    }
}

/// A custom rule being added or edited in the Issue links section.
#[derive(Clone, Debug, Default)]
struct IssueLinkDraft {
    /// The index of the rule being edited, or None for a new rule.
    editing: Option<usize>,
    pattern: String,
    url: String,
    remote_contains: String,
    /// Why the last save was refused.
    problem: Option<String>,
}

/// Where the draft rule is kept while the Settings window is open.
/// How much larger tr("Larger text") draws the interface, on top of its zoom.
const LARGER_TEXT: f32 = 1.25;

fn issue_link_draft_id() -> egui::Id {
    egui::Id::unique("issue_link_draft")
}

impl NiceGitApp {
    pub fn settings_window(&mut self, ctx: &egui::Context) {
        // The GitHub Enterprise text is a draft: it is kept while the window is open, and read
        // again from the saved hosts the next time the window opens.
        let draft_id = egui::Id::unique("github_enterprise_draft");
        let gitlab_draft_id = egui::Id::unique("gitlab_hosts_draft");
        if !self.show_settings {
            ctx.data_mut(|data| {
                data.remove::<String>(draft_id);
                data.remove::<String>(gitlab_draft_id);
                data.remove::<IssueLinkDraft>(issue_link_draft_id());
                data.remove::<crate::custom_actions::ActionDraft>(egui::Id::unique("custom_action_draft"));
            });
            crate::ui::ai_draft::forget_key_draft(ctx);
            crate::ui::gitea_settings::forget_drafts(ctx);
            crate::ui::forge_settings::forget_drafts(ctx);
            return;
        }
        let mut open = true;
        // Escape closes Settings, unless it is closing one of the window's own menus.
        if !egui::Popup::is_any_open(ctx) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            open = false;
        }
        let mut reload_diff = false;
        let mut show_shortcuts = false;
        let mut take_tour = false;
        // The window stays below the toolbar and never grows past the app's window: its title bar,
        // with the close button, stays on screen and the settings scroll beneath it.
        let area = ctx.content_rect().with_min_y(ctx.content_rect().top().max(self.toolbar_bottom + 8.0));
        let max_height = (area.height() - 130.0).max(200.0);
        let window_id = egui::Id::unique("settings window");
        // A window's width includes its frame's margins and stroke.
        let frame = super::windows::frame(ctx);
        let outer_width = (SETTINGS_WIDTH + frame.total_margin().sum().x).min(area.width() - 16.);

        egui::Window::new(tr("Settings"))
            .id(window_id)
            .frame(frame)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            // One width from the first frame, so nothing moves while the window settles. It fits
            // the widest row, the theme tiles, so the title bar spans the whole window.
            .default_width(outer_width)
            .min_width(outer_width)
            .max_width(outer_width)
            .default_height(max_height)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(area.center())
            .constrain_to(area)
            .show(ctx, |ui| {
              super::reading_style(ui);
              let viewport = ui.data(|data| data.get_temp::<egui::Rect>(egui::Id::unique("settings viewport"))).unwrap_or(egui::Rect::NOTHING);
              ui.horizontal_top(|ui| {
              egui::ScrollArea::vertical().id_salt("settings navigation").max_width(NAV_WIDTH).max_height(max_height).show(ui,|ui|settings_nav(ui, viewport));
              // A rule beside the settings, drawn once their height is known. egui's separator
              // would take the row's whole height, which grows with the window every frame.
              let (rule, _) = ui.allocate_exact_size(egui::vec2(9.0, 0.0), egui::Sense::hover());
              let scroll = egui::ScrollArea::vertical().id_salt("settings-scroll").max_height(max_height).min_scrolled_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
               // The row around the list and the settings lays out left to right; the settings
               // themselves stack.
               ui.vertical(|ui| {
                ui.set_width((ui.available_width()-15.).max(280.));
                ui.spacing_mut().item_spacing.y=6.;
                let c = super::reading_colors(ui);
                settings_anchor(ui, 0);
                super::section_heading(ui, tr("General"));
                ui.horizontal(|ui| {
                    ui.label(tr("Language"));
                    let current = self.settings.language;
                    let mut chosen = None;
                    egui::ComboBox::from_id_salt("language").selected_text(language_name(current)).show_ui(ui, |ui| {
                        for choice in Language::ALL {
                            if ui.selectable_label(choice == current, language_name(choice)).clicked() && choice != current {
                                chosen = Some(choice);
                            }
                        }
                    });
                    if let Some(choice) = chosen {
                        self.set_language(ctx, choice);
                    }
                });
                ui.label(RichText::new(tr("Translations may be incomplete. Corrections are welcome on GitHub.")).small().color(c.muted));
                ui.add_space(6.0);
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.check_for_updates, tr("Check for new versions"));
                ui.label(
                    RichText::new(tr("Asks GitHub once a day for the latest version number. Nothing else is sent.")).small().color(c.muted),
                );
                ui.add_space(4.0);
                self.update_check_controls(ui);
                ui.add_space(10.0);
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.notify_when_finished, tr("Notify me when work finishes in the background"));
                ui.label(
                    RichText::new(tr("Shows a desktop notification when an action you started finishes while NiceGit is not in focus."))
                        .small()
                        .color(c.muted),
                );
                ui.add_space(10.0);
                settings_anchor(ui, 1);
                super::section_heading(ui, tr("Appearance"));
                ui.horizontal(|ui| {
                    for (value, label) in [(Appearance::System, tr("System")), (Appearance::Light, tr("Light")), (Appearance::Dark, tr("Dark"))] {
                        ui.selectable_value(&mut self.settings.appearance, value, label);
                    }
                });
                let separate = self.settings.use_dark_theme;
                let title = if separate { tr("Light mode theme") } else { tr("Theme") };
                ui.label(RichText::new(title).small().color(c.muted));
                ui.add_space(2.0);
                // With a separate dark theme, this row is the light one, so it previews in light.
                let preview_dark = if separate { false } else { ui.visuals().dark_mode };
                // Wrap tiles when zoom or the available width leaves less room.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(TILE_GAP, 10.0);
                    for choice in theme::ColorTheme::ALL {
                        if theme_tile(ui, choice, self.settings.color_theme == choice, preview_dark).clicked() {
                            self.settings.color_theme = choice;
                        }
                    }
                });
                ui.add_space(4.0);
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.use_dark_theme, tr("Use a different theme in dark mode"));
                if self.settings.use_dark_theme {
                    ui.label(RichText::new(tr("Dark mode theme")).small().color(c.muted));
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(TILE_GAP, 10.0);
                        for choice in theme::ColorTheme::ALL {
                            if theme_tile(ui, choice, self.settings.dark_color_theme == choice, true).clicked() {
                                self.settings.dark_color_theme = choice;
                            }
                        }
                    });
                }
                ui.add_space(10.0);
                super::section_heading(ui, tr("Graph colours"));
                for palette in [GraphPalette::Standard, GraphPalette::ColorBlindSafe, GraphPalette::Muted, GraphPalette::Pastel] {
                    ui.horizontal(|ui| {
                        // A fixed-width label column keeps every row's swatches at the same x.
                        let label_size = egui::vec2(150.0, ui.spacing().interact_size.y);
                        ui.allocate_ui_with_layout(label_size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            // The space is otherwise shrunk to the label's own width.
                            ui.set_min_width(label_size.x);
                            if crate::tools::widgets::radio(ui, self.settings.graph_palette == palette, palette.title()).clicked() {
                                self.settings.graph_palette = palette;
                            }
                        });
                        let previous = theme::graph_palette();
                        theme::set_graph_palette(palette);
                        for index in 0..theme::GRAPH_COLOR_COUNT {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 6.5, theme::graph_color(index));
                        }
                        theme::set_graph_palette(previous);
                    });
                }
                ui.add_space(10.0);
                settings_anchor(ui, 2);
                super::section_heading(ui, tr("Diffs"));
                reload_diff |=
                    crate::tools::widgets::checkbox(ui, true, &mut self.settings.ignore_whitespace, tr("Hide whitespace-only changes"))
                        .changed();
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.split_diff, tr("Show diffs side by side"));
                // Said plainly when the choice is not in effect at the panel's current width.
                let minimum = crate::diff_view::MIN_SPLIT_WIDTH;
                let too_narrow = self.diff_panel_width.is_some_and(|width| !crate::diff_view::split_fits(width));
                let (note, color) = if self.settings.split_diff && too_narrow {
                    (
                        tr_fmt!("Not in effect now: the diff panel is narrower than {minimum} points. Widen it to see both sides.", minimum = minimum),
                        theme::of(ui).warning,
                    )
                } else {
                    (tr_fmt!("Needs a diff panel at least {minimum} points wide.", minimum = minimum), theme::of(ui).muted)
                };
                // A warning is set at body size so it reads as clearly as the setting it explains.
                let note = RichText::new(note).color(color);
                ui.label(if too_narrow && self.settings.split_diff { note } else { note.small() });
                // Words takes the place of side by side while it is on.
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.word_diff, tr("Show changed words inline"));
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.syntax_highlighting, tr("Syntax highlighting"));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(tr("External editor"));
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.external_editor).hint_text("code, zed, subl…").desired_width(180.0),
                    );
                    field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("External editor")));
                })
                .response
                .on_hover_text(
                    tr("The command that opens a file in your editor; the file's path is added after it. Changed files then offer Open in it."),
                );
                ui.add_space(10.0);
                settings_anchor(ui, 3);
                super::section_heading(ui, tr("Committing"));
                ui.horizontal(|ui| {
                    ui.label("Conventional Commits");
                    for choice in crate::conventional::ConventionalCommits::ALL {
                        ui.selectable_value(&mut self.settings.conventional_commits, choice, choice.title());
                    }
                })
                .response
                .on_hover_text(
                    tr("Offers a type menu, scope, and Breaking above the summary, which write the type into the summary. Automatic turns this on when at least five of the last twenty commits use the convention."),
                );
                ui.add_space(10.0);
                self.claude_section(ui);
                ui.add_space(10.0);
                settings_anchor(ui, 4);
                super::section_heading(ui, tr("Repository"));
                crate::tools::widgets::checkbox(
                    ui,
                    true,
                    &mut self.settings.auto_refresh,
                    tr("Refresh automatically when files change outside NiceGit"),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Fetch from remotes"));
                    for (minutes, label) in [(0, tr("Off")), (5, tr("5 min")), (15, tr("15 min")), (30, tr("30 min")), (60, tr("1 hour"))] {
                        ui.selectable_value(&mut self.settings.auto_fetch_minutes, minutes, label);
                    }
                })
                .response
                .on_hover_text(tr("How often the open repository is fetched in the background, so ahead and behind counts stay current"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Pull with"));
                    egui::ComboBox::from_id_salt("pull_with").selected_text(self.settings.pull_setting.title()).show_ui(ui, |ui| {
                        for choice in crate::settings::PullSetting::ALL {
                            ui.selectable_value(&mut self.settings.pull_setting, choice, choice.title());
                        }
                    });
                })
                .response
                .on_hover_text(
                    tr("How Pull brings in the upstream's commits. Follow Git's settings reads pull.rebase, branch.<name>.rebase and pull.ff; with none of them set, Pull only fast-forwards. The Fetch and Pull menu also runs a merge or rebase pull once."),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Clone into"));
                    match self.settings.clone_folder.as_ref() {
                        Some(folder) => {
                            ui.add(egui::Label::new(RichText::new(folder.display().to_string()).monospace()).truncate())
                                .on_hover_text(folder.display().to_string());
                        }
                        None => {
                            ui.label(RichText::new(tr("Not set")).color(c.muted));
                        }
                    }
                    if ui.button(tr("Choose…")).on_hover_text(tr("Clones go into this folder by default")).clicked() {
                        if let Some(folder) = crate::file_dialog::pick_folder(tr("Default folder for clones")) {
                            self.settings.clone_folder = Some(folder);
                        }
                    }
                    if ui.add_enabled(self.settings.clone_folder.is_some(), egui::Button::new(tr("Clear"))).clicked() {
                        self.settings.clone_folder = None;
                    }
                })
                .response
                .on_hover_text(tr("The Clone dialog fills in its destination from this folder. The first clone's parent folder is remembered when none is set."));
                ui.add_space(10.0);
                super::section_heading(ui, tr("Snapshots"));
                crate::tools::widgets::checkbox(ui, true, &mut self.settings.snapshots_enabled, tr("Save snapshots of my working files"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(tr("Save every"));
                    for (minutes, label) in [(1, tr("1 min")), (5, tr("5 min")), (15, tr("15 min"))] {
                        ui.selectable_value(&mut self.settings.snapshot_interval_minutes, minutes, label);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Keep for"));
                    for (days, label) in [(1, tr("1 day")), (7, tr("7 days")), (30, tr("30 days"))] {
                        ui.selectable_value(&mut self.settings.snapshot_keep_days, days, label);
                    }
                });
                ui.label(
                    RichText::new(tr("Snapshots stay in this repository under refs/nicegit/snapshots and are never pushed by NiceGit. A git push --mirror would send them. Files over 20 MB are skipped."))
                        .small()
                        .color(c.muted),
                );
                ui.add_space(10.0);
                super::section_heading(ui, tr("Custom actions"));
                self.custom_actions_section(ui);
                ui.add_space(10.0);
                settings_anchor(ui, 5);
                super::section_heading(ui, "GitHub");
                ui.checkbox(&mut self.settings.show_branch_checks, tr("Show pull request checks on branches"))
                    .on_hover_text(tr("A dot on a branch's label and in the sidebar shows whether its open pull or merge request's checks passed, failed, or are pending. Turning this off also stops reading them."));
                ui.add_space(10.0);
                super::section_heading(ui, "GitHub Enterprise");
                let mut draft = ui
                    .ctx()
                    .data(|data| data.get_temp::<String>(draft_id))
                    .unwrap_or_else(|| self.settings.github_enterprise_hosts.join("\n"));
                ui.label(
                    RichText::new(tr("Remotes on these hosts get pull requests, issues, and Open on GitHub, as github.com remotes do."))
                        .small()
                        .color(c.muted),
                );
                ui.add_space(4.0);
                let field = ui.add(
                    egui::TextEdit::multiline(&mut draft)
                        .hint_text(tr("One hostname per line, such as github.example.com"))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("GitHub Enterprise hosts")));
                let (valid, invalid) = crate::settings::parse_enterprise_hosts(&draft);
                // Only valid hostnames are saved; the rest stay in the box, named below.
                if valid != self.settings.github_enterprise_hosts {
                    self.settings.github_enterprise_hosts = valid;
                }
                if !invalid.is_empty() {
                    let text = tr_fmt!("Not saved, as these are not hostnames: {hosts}. Use a name such as github.example.com, without https:// or a port.", hosts = invalid.join(", "));
                    ui.label(RichText::new(text).small().color(c.warning));
                }
                ui.ctx().data_mut(|data| data.insert_temp(draft_id, draft));
                ui.add_space(10.0);
                super::section_heading(ui, "GitLab");
                // As the GitHub Enterprise text, a draft kept while the window is open.
                let gitlab_draft_id = egui::Id::unique("gitlab_hosts_draft");
                let mut gitlab_draft = ui
                    .ctx()
                    .data(|data| data.get_temp::<String>(gitlab_draft_id))
                    .unwrap_or_else(|| self.settings.gitlab_hosts.join("\n"));
                ui.label(RichText::new(tr("Remotes on these hosts get Open on GitLab links, as gitlab.com remotes do.")).small().color(c.muted));
                ui.add_space(4.0);
                let field = ui.add(
                    egui::TextEdit::multiline(&mut gitlab_draft)
                        .hint_text(tr("One hostname per line, such as gitlab.example.com"))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("GitLab hosts")));
                let (valid, invalid) = crate::settings::parse_gitlab_hosts(&gitlab_draft);
                if valid != self.settings.gitlab_hosts {
                    self.settings.gitlab_hosts = valid;
                }
                if !invalid.is_empty() {
                    let text = tr_fmt!("Not saved, as these are not hostnames: {hosts}. Use a name such as gitlab.example.com, without https:// or a port.", hosts = invalid.join(", "));
                    ui.label(RichText::new(text).small().color(c.warning));
                }
                ui.ctx().data_mut(|data| data.insert_temp(gitlab_draft_id, gitlab_draft));
                ui.add_space(10.0);
                self.gitea_section(ui);
                ui.add_space(10.0);
                self.forge_credential_sections(ui);
                ui.add_space(10.0);
                self.issue_links_section(ui);
                ui.add_space(10.0);
                settings_anchor(ui, 6);
                super::section_heading(ui, tr("Layout"));
                ui.horizontal(|ui| {
                    ui.label(tr("Interface size"));
                    let zoom = ctx.zoom_factor();
                    let step = |zoom: f32, by: f32| ((zoom + by) * 10.0).round() / 10.0;
                    if ui
                        .add_enabled(zoom > crate::app::MIN_ZOOM + 0.01, egui::Button::new("−"))
                        .on_hover_text(tr("Smaller (Ctrl/Cmd-minus)"))
                        .clicked()
                    {
                        ctx.set_zoom_factor(step(zoom, -0.1).max(crate::app::MIN_ZOOM));
                    }
                    ui.label(RichText::new(format!("{:.0}%", zoom * 100.0)).monospace());
                    if ui
                        .add_enabled(zoom < crate::app::MAX_ZOOM - 0.01, egui::Button::new("+"))
                        .on_hover_text(tr("Larger (Ctrl/Cmd-plus)"))
                        .clicked()
                    {
                        ctx.set_zoom_factor(step(zoom, 0.1).min(crate::app::MAX_ZOOM));
                    }
                    if ui.add_enabled((zoom - 1.0).abs() > 0.01, egui::Button::new(tr("Normal size"))).on_hover_text("Ctrl/Cmd-0").clicked() {
                        ctx.set_zoom_factor(1.0);
                    }
                });
                ui.add_space(4.0);
                if ui.button(tr("Restore default panel widths")).on_hover_text(tr("Columns and panels return to their original sizes")).clicked() {
                    crate::app::restore_panel_widths(ctx);
                    self.settings.history_columns.widths.clear();
                }
                ui.add_space(10.0);
                settings_anchor(ui, 7);
                super::section_heading(ui, tr("Accessibility"));
                let mut larger = self.settings.larger_text;
                let larger_box = widgets::checkbox(ui, true, &mut larger, tr("Larger text"))
                    .on_hover_text(tr("Draws the interface a quarter larger again, on top of the interface size"));
                if larger_box.changed() {
                    self.settings.larger_text = larger;
                    let zoom = ctx.zoom_factor();
                    let zoom = if larger { zoom * LARGER_TEXT } else { zoom / LARGER_TEXT };
                    ctx.set_zoom_factor(zoom.clamp(crate::app::MIN_ZOOM, crate::app::MAX_ZOOM));
                }
                let mut reduce = self.settings.reduce_motion;
                let reduce_box = widgets::checkbox(ui, true, &mut reduce, tr("Reduce motion"))
                    .on_hover_text(tr("Switches off the fades and eased movements in the interface"));
                if reduce_box.changed() {
                    self.settings.reduce_motion = reduce;
                    crate::theme::set_reduce_motion(ctx, reduce);
                }
               });
              });
              ui.painter().vline(rule.center().x, rule.top()..=scroll.inner_rect.bottom(), ui.visuals().widgets.noninteractive.bg_stroke);
              ui.data_mut(|data| data.insert_temp(egui::Id::unique("settings viewport"), scroll.inner_rect));
              });
                // The version and shortcuts stay below the scrolling settings, always in view.
                ui.separator();
                let c = super::reading_colors(ui);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("NiceGit {}", env!("CARGO_PKG_VERSION"))).small().color(c.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Laid out from the right, so the links read Report a problem, Request a feature,
                        // Keyboard shortcuts.
                        if ui.link(tr("Keyboard shortcuts")).clicked() {
                            show_shortcuts = true;
                        }
                        if ui.link(tr("Take the tour")).clicked() {
                            take_tour = true;
                        }
                        if ui.link(tr("Request a feature")).clicked() {
                            crate::ui::changes::open_url(nicegit_core::feedback::FEATURE_REQUEST_URL);
                        }
                        if ui.link(tr("Report a problem")).clicked() {
                            crate::ui::changes::open_url(&crate::updates::bug_report_url());
                        }
                    });
                });
            });
        widgets::name_window_title(ctx, window_id, tr("Settings"));
        if reload_diff {
            self.reload_diff();
        }
        self.show_settings = open;
        self.show_shortcuts |= show_shortcuts;
        if take_tour {
            self.show_settings = false;
            self.onboarding = Some(crate::ui::onboarding::Onboarding::Intro);
        }
    }

    /// The Issue links section: whether `#123` links to the host, and the custom rules with their
    /// inline form. A rule is saved only when it checks out; the problem is shown otherwise.
    fn issue_links_section(&mut self, ui: &mut egui::Ui) {
        let c = super::reading_colors(ui);
        super::section_heading(ui, tr("Issue links"));
        crate::tools::widgets::checkbox(ui, true, &mut self.settings.link_host_issues, tr("Link #123 to the repository's host"));
        ui.label(
            RichText::new(
                tr("For the origin remote on GitHub, GitLab, or Bitbucket, #123 links to the issue (on GitLab, !123 to the merge request). On Azure DevOps, AB#123 links to the work item."),
            )
            .small()
            .color(c.muted),
        );
        ui.add_space(6.0);

        let mut draft: Option<IssueLinkDraft> = ui.ctx().data(|data| data.get_temp(issue_link_draft_id()));
        let mut remove = None;
        let mut edit = None;
        if self.settings.issue_links.is_empty() {
            ui.label(RichText::new(tr("No custom rules. A rule can link text such as JIRA-7 to your tracker.")).small().color(c.muted));
        }
        for (index, rule) in self.settings.issue_links.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&rule.pattern).monospace());
                    ui.label(RichText::new(&rule.url).small().color(c.muted));
                    if !rule.remote_contains.trim().is_empty() {
                        let text =
                            tr_fmt!("Only for repositories whose remote contains \"{remote}\"", remote = rule.remote_contains.trim());
                        ui.label(RichText::new(text).small().color(c.muted));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Remove")).on_hover_text(tr("Remove this rule")).clicked() {
                        remove = Some(index);
                    }
                    if ui.button(tr("Edit")).on_hover_text(tr("Change this rule")).clicked() {
                        edit = Some(index);
                    }
                });
            });
        }
        if remove.is_some() {
            draft = None;
        }
        if let Some(index) = remove {
            self.settings.issue_links.remove(index);
        }
        if let Some(index) = edit {
            let rule = &self.settings.issue_links[index];
            draft = Some(IssueLinkDraft {
                editing: Some(index),
                pattern: rule.pattern.clone(),
                url: rule.url.clone(),
                remote_contains: rule.remote_contains.clone(),
                problem: None,
            });
        }
        if draft.is_none() && ui.button(tr("Add rule")).on_hover_text(tr("Add a rule that links text in messages")).clicked() {
            draft = Some(IssueLinkDraft::default());
        }

        // Set when the form closes: after a save that checks out, or Cancel.
        let mut close = false;
        if let Some(form) = draft.as_mut() {
            ui.add_space(6.0);
            ui.label(tr("Pattern (a regular expression)"));
            let field = ui.add(egui::TextEdit::singleline(&mut form.pattern).hint_text(r"\b[A-Z]+-\d+\b").desired_width(f32::INFINITY));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Rule pattern")));
            ui.label(tr("Address to open ($0 is the match, $1 to $9 its groups)"));
            let field = ui.add(
                egui::TextEdit::singleline(&mut form.url).hint_text("https://example.atlassian.net/browse/$1").desired_width(f32::INFINITY),
            );
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Rule address")));
            ui.label(tr("Only for repositories whose remote contains (empty for all)"));
            let field =
                ui.add(egui::TextEdit::singleline(&mut form.remote_contains).hint_text("github.com/acme").desired_width(f32::INFINITY));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Rule remote filter")));
            if let Some(problem) = &form.problem {
                ui.label(RichText::new(problem).color(c.warning));
            }
            ui.horizontal(|ui| {
                if ui.button(tr("Save rule")).clicked() {
                    let rule = IssueLinkRule {
                        pattern: form.pattern.clone(),
                        url: form.url.trim().to_string(),
                        remote_contains: form.remote_contains.trim().to_string(),
                    };
                    match check_rule(&rule) {
                        Ok(()) => {
                            match form.editing {
                                Some(index) if index < self.settings.issue_links.len() => self.settings.issue_links[index] = rule,
                                _ => self.settings.issue_links.push(rule),
                            }
                            close = true;
                        }
                        Err(problem) => form.problem = Some(problem),
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    close = true;
                }
            });
        }
        if close {
            draft = None;
        }
        ui.ctx().data_mut(|data| {
            if let Some(form) = draft {
                data.insert_temp(issue_link_draft_id(), form);
            } else {
                data.remove::<IssueLinkDraft>(issue_link_draft_id());
            }
        });
    }
}

/// A theme's tile in Settings: a miniature window in that theme's backdrop, sidebar, card, and
/// accent, with its name beneath.
fn theme_tile(ui: &mut egui::Ui, choice: theme::ColorTheme, selected: bool, dark: bool) -> egui::Response {
    use egui::{pos2, vec2, CornerRadius, Rect, Stroke};
    let c = theme::of(ui);
    let (rect, response) = ui.allocate_exact_size(TILE_SIZE, egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = theme::preview(choice, dark);
    let painter = ui.painter();
    let preview = Rect::from_min_size(rect.min, vec2(rect.width(), 60.0));
    let hovered = response.hovered();
    // The backdrop gradient, inset so the rounded frame drawn over it covers its square corners.
    theme::paint_backdrop_of(painter, preview.shrink(1.0), choice, dark);
    let ring = ui.visuals().window_fill;
    painter.rect_stroke(preview.expand(2.0), CornerRadius::same(10), Stroke::new(4.0, ring), egui::StrokeKind::Inside);
    // Sidebar lines on the backdrop.
    for (row, width) in [(0, 15.0), (1, 20.0), (2, 12.0)] {
        let y = preview.top() + 14.0 + row as f32 * 8.0;
        painter.line_segment(
            [pos2(preview.left() + 9.0, y), pos2(preview.left() + 9.0 + width, y)],
            Stroke::new(2.5, p.text.gamma_multiply(0.35)),
        );
    }
    // The floating card, with a selected row, an accent pill, and two graph lines.
    let card = Rect::from_min_max(pos2(preview.left() + 34.0, preview.top() + 8.0), pos2(preview.right() - 7.0, preview.bottom() - 7.0));
    painter.rect(card, CornerRadius::same(5), p.window, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let row = Rect::from_min_size(pos2(card.left() + 3.0, card.top() + 12.0), vec2(card.width() - 6.0, 9.0));
    painter.rect_filled(row, CornerRadius::same(3), p.selection);
    painter.rect_filled(Rect::from_min_size(pos2(card.left() + 6.0, card.top() + 4.0), vec2(16.0, 5.0)), CornerRadius::same(3), p.accent);
    for (i, y) in [card.top() + 16.5, card.top() + 28.0, card.top() + 38.0].into_iter().enumerate() {
        painter.circle_filled(pos2(card.left() + 12.0, y), 2.6, if i == 1 { p.accent.gamma_multiply(0.6) } else { p.accent });
        painter.line_segment(
            [pos2(card.left() + 19.0, y), pos2(card.right() - 6.0 - i as f32 * 5.0, y)],
            Stroke::new(2.0, p.text.gamma_multiply(0.3)),
        );
    }
    painter.line_segment(
        [pos2(card.left() + 12.0, card.top() + 16.5), pos2(card.left() + 12.0, card.top() + 38.0)],
        Stroke::new(1.5, p.accent),
    );
    // The frame: the current accent and a check when chosen, a soft edge otherwise.
    let frame = if selected {
        Stroke::new(2.0, c.accent)
    } else if hovered {
        Stroke::new(1.0, c.muted)
    } else {
        Stroke::new(1.0, c.border)
    };
    painter.rect_stroke(preview.shrink(2.0), CornerRadius::same(6), frame, egui::StrokeKind::Outside);
    if selected {
        let badge = pos2(preview.right() - 2.0, preview.top() + 2.0);
        painter.circle_filled(badge, 8.0, c.accent);
        painter.text(badge, egui::Align2::CENTER_CENTER, egui_phosphor::regular::CHECK, egui::FontId::proportional(10.5), c.accent_text);
    }
    let font = if selected { theme::strong(12.0) } else { egui::FontId::proportional(12.0) };
    let text = if selected || hovered { ui.visuals().text_color() } else { c.muted };
    painter.text(pos2(rect.center().x, preview.bottom() + 12.0), egui::Align2::CENTER_CENTER, choice.title(), font, text);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, choice.title()));
    response
}
