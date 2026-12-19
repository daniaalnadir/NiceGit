//! The prompt that asks before a repository whose own Git settings run programs is opened.

use egui::RichText;
use nicegit_core::repo_trust::RiskySetting;

use crate::i18n::tr;
use crate::theme;
use crate::tools::widgets;

/// What the person chose in the prompt.
pub enum TrustChoice {
    Pending,
    Trust,
    Decline,
}

/// Lists the settings that run programs, and asks whether to open the repository with them.
pub fn show(ui: &mut egui::Ui, path: &std::path::Path, settings: &[RiskySetting]) -> TrustChoice {
    let c = theme::of(ui);
    ui.heading(tr("Trust this repository?"));
    ui.add_space(4.0);
    ui.label(RichText::new(path.display().to_string()).small().color(c.muted));
    ui.add_space(8.0);
    ui.label(tr("This repository's own Git settings run programs. NiceGit runs Git in it automatically, so these programs would run as soon as it opens:"));
    ui.add_space(8.0);
    for setting in settings {
        ui.label(RichText::new(format!("{} = {}", setting.key, setting.value)).monospace());
        ui.label(RichText::new(&setting.origin).small().color(c.muted));
        ui.add_space(4.0);
    }
    ui.add_space(4.0);
    ui.label(tr("Only trust it if you know where it came from."));
    ui.add_space(16.0);
    let mut choice = TrustChoice::Pending;
    ui.horizontal(|ui| {
        if widgets::primary_button(ui, tr("Trust and open"), true).clicked() {
            choice = TrustChoice::Trust;
        }
        if ui.button(tr("Don't open")).clicked() {
            choice = TrustChoice::Decline;
        }
    });
    choice
}
