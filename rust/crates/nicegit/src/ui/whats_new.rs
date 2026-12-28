//! Release highlights are bundled with the running binary. No extra network
//! request or remote markup is needed to read them.
use super::onboarding::Pose;
use crate::{
    app::NiceGitApp,
    i18n::{tr, tr_fmt},
    theme,
    tools::widgets,
    updates::CURRENT_VERSION,
};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::updates::is_newer;

fn release_notes(version: &str) -> Vec<String> {
    let log = include_str!("../../../../../CHANGELOG.md");
    let mut notes: Vec<String> = vec![];
    let mut active = false;
    for line in log.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if active {
                break;
            }
            active = title.split_whitespace().next() == Some(version);
        } else if active {
            if let Some(item) = line.strip_prefix("- ") {
                notes.push(item.replace('`', ""));
            } else if let Some(item) = notes.last_mut().filter(|_| line.starts_with("  ")) {
                item.push(' ');
                item.push_str(&line.trim().replace('`', ""));
            }
        }
    }
    notes
}

impl NiceGitApp {
    pub(crate) fn initialise_highlights(&mut self) {
        // A fresh installation starts with the running version already seen.
        // Preferences predating version tracking were written by an older build.
        self.new_version_notice = self.settings.last_seen_version.as_deref().is_none_or(|old| is_newer(CURRENT_VERSION, old));
    }
    fn acknowledge_highlights(&mut self) {
        self.new_version_notice = false;
        if self.settings.last_seen_version.as_deref().is_none_or(|old| !is_newer(old, CURRENT_VERSION)) {
            self.settings.last_seen_version = Some(CURRENT_VERSION.into());
        }
    }
    pub(crate) fn open_highlights(&mut self) {
        self.acknowledge_highlights();
        self.show_whats_new = true;
    }
    pub(super) fn highlights_notice(&mut self, ui: &mut Ui) {
        if !self.new_version_notice || self.onboarding.is_some() || self.show_settings {
            return;
        }
        let c = super::reading_colors(ui);
        let frame = egui::Frame::new().fill(c.subtle_bg).inner_margin(egui::Margin::symmetric(14, 5));
        egui::Panel::bottom("release highlights notice").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::SPARKLE).color(c.accent));
                ui.label(tr_fmt!("Updated to NiceGit {version}", version = CURRENT_VERSION));
                if ui.link(tr("What’s New")).clicked() {
                    self.open_highlights();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icon::X, tr("Dismiss"), true).clicked() {
                        self.acknowledge_highlights();
                    }
                });
            });
        });
    }
    pub(crate) fn whats_new_window(&mut self, ctx: &egui::Context) {
        if !self.show_whats_new {
            return;
        }
        let mut open = true;
        if !egui::Popup::is_any_open(ctx) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.show_whats_new = false;
            return;
        }
        let id = egui::Id::unique("whats new");
        let area = ctx.content_rect();
        let mut close = false;
        let mut details = false;
        egui::Window::new(tr("What’s New"))
            .id(id)
            .frame(super::windows::frame(ctx))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(area.center())
            .default_width(592.0_f32.min(area.width() - 32.))
            .show(ctx, |ui| {
                super::reading_style(ui);
                let c = super::reading_colors(ui);
                ui.horizontal(|ui| {
                    self.sprig_picture(ui, Pose::Cheer, 80.);
                    ui.add_space(8.);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("NiceGit {CURRENT_VERSION}")).font(theme::strong(24.)));
                        ui.label(RichText::new(tr("Release highlights")).color(c.muted));
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height((area.height() - 235.).max(120.)).id_salt("release highlights").show(ui, |ui| {
                    let notes = release_notes(CURRENT_VERSION);
                    if CURRENT_VERSION == "2.13.0" {
                        highlight(
                            ui,
                            icon::LAYOUT,
                            "Mission Control",
                            tr("See open repositories and start agent tasks in separate worktrees."),
                        );
                        highlight(
                            ui,
                            icon::GIT_MERGE,
                            tr("Simulate merge"),
                            tr("Try combining branches and see conflicts before changing your checkout."),
                        );
                        highlight(
                            ui,
                            icon::CLOCK_COUNTER_CLOCKWISE,
                            tr("Time Machine"),
                            tr("Compare past states and recover work from a snapshot or the reflog."),
                        );
                    } else {
                        for item in notes.iter().take(3) {
                            let (title, body) = item.split_once(". ").unwrap_or((item, ""));
                            highlight(ui, icon::CHECK_CIRCLE, title, body);
                        }
                        if notes.is_empty() {
                            ui.label(tr("See the full release notes on GitHub."));
                        }
                    }
                    if !notes.is_empty() {
                        ui.collapsing(tr("Release notes"), |ui| {
                            for note in &notes {
                                ui.label(note);
                                ui.add_space(6.);
                            }
                        });
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    details = ui.link(tr("View release on GitHub")).clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::primary_button(ui, tr("Close"), true).clicked();
                    });
                });
            });
        widgets::name_window_title(ctx, id, tr("What’s New"));
        if details {
            super::changes::open_url(&format!("https://github.com/daniaalnadir/NiceGit/releases/tag/v{CURRENT_VERSION}"));
        }
        self.show_whats_new = open && !close;
    }
}

fn highlight(ui: &mut Ui, glyph: &str, title: &str, description: &str) {
    let c = super::reading_colors(ui);
    ui.add_space(6.);
    ui.horizontal_top(|ui| {
        ui.add_sized([32., 26.], egui::Label::new(RichText::new(glyph).size(22.).color(c.accent)));
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 12.).max(120.));
            ui.spacing_mut().item_spacing.y = 3.;
            ui.add(egui::Label::new(RichText::new(title).font(theme::strong(16.))).wrap());
            if !description.is_empty() {
                ui.add(egui::Label::new(RichText::new(description).color(c.muted)).wrap());
            }
        });
    });
    ui.add_space(5.);
}

#[cfg(test)]
mod tests {
    #[test]
    fn highlights_use_the_exact_release() {
        let notes = super::release_notes("2.13.0");
        assert!(notes.len() >= 3 && notes[0].contains("Mission Control"));
        assert!(!notes.iter().any(|line| line.contains("## ") || line.contains("Claude Opus and Sonnet requests")));
        assert!(super::release_notes("2.13").is_empty());
    }
}
