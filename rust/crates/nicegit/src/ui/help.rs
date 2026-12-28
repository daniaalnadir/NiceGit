//! The Help menu, opened from the question mark beside Settings at the foot of the sidebar: updates,
//! ways to learn NiceGit, and feedback.

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::i18n::tr;
use crate::theme;
use crate::tools::widgets;

/// What was chosen in the Help menu.
#[derive(Clone, Copy)]
enum HelpChoice {
    CheckForUpdates,
    WhatsNew,
    Shortcuts,
    Tour,
    ReportProblem,
    RequestFeature,
}

/// The menu's sections and items, and what was chosen this frame.
fn help_menu(ui: &mut Ui) -> Option<HelpChoice> {
    let c = theme::of(ui);
    ui.set_min_width(220.0);
    let sections = [
        (
            tr("Updates"),
            vec![
                (icon::CLOUD_ARROW_DOWN, tr("Check for updates…"), HelpChoice::CheckForUpdates),
                (icon::SPARKLE, tr("What’s New"), HelpChoice::WhatsNew),
            ],
        ),
        (
            tr("Learn"),
            vec![
                (icon::KEYBOARD, tr("Keyboard shortcuts"), HelpChoice::Shortcuts),
                (icon::GRADUATION_CAP, tr("Take the tour"), HelpChoice::Tour),
            ],
        ),
        (
            tr("Feedback"),
            vec![
                (icon::BUG, tr("Report a problem"), HelpChoice::ReportProblem),
                (icon::LIGHTBULB, tr("Request a feature"), HelpChoice::RequestFeature),
            ],
        ),
    ];
    let mut chosen = None;
    for (index, (title, items)) in sections.iter().enumerate() {
        if index > 0 {
            ui.separator();
        }
        ui.label(RichText::new(*title).small().color(c.muted));
        for (glyph, label, choice) in items {
            if ui.button(format!("{glyph}  {label}")).clicked() {
                ui.close();
                chosen = Some(*choice);
            }
        }
    }
    chosen
}

impl NiceGitApp {
    /// The Help button and its menu.
    pub fn help_button(&mut self, ui: &mut Ui) {
        let button = widgets::icon_button(ui, icon::QUESTION, tr("Help"), true);
        let mut chosen = None;
        egui::Popup::menu(&button).show(|ui| chosen = help_menu(ui));
        match chosen {
            Some(HelpChoice::WhatsNew) => self.open_highlights(),
            Some(HelpChoice::CheckForUpdates) => self.open_update_window(),
            Some(HelpChoice::Shortcuts) => self.show_shortcuts = true,
            Some(HelpChoice::Tour) => self.onboarding = Some(crate::ui::onboarding::Onboarding::Intro),
            Some(HelpChoice::ReportProblem) => crate::ui::changes::open_url(&crate::updates::bug_report_url()),
            Some(HelpChoice::RequestFeature) => crate::ui::changes::open_url(nicegit_core::feedback::FEATURE_REQUEST_URL),
            None => {}
        }
    }
}
