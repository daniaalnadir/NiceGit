//! The notice along the bottom of the window when a newer NiceGit is out, the update controls in
//! Settings, and the Check for updates window from the Help menu.

use egui::RichText;
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::i18n::{tr, tr_fmt};
use crate::install::{manual_update_hint, offers_install};
use crate::theme;
use crate::tools::widgets;
use crate::ui::onboarding::Pose;
use crate::updates::{UpdateMode, UpdateStatus, CURRENT_VERSION, RELEASES_PAGE};

impl NiceGitApp {
    /// The slim bar along the bottom of the window, shown while a newer version is known and was
    /// not dismissed. It is declared before the panels, so it spans the window's full width.
    pub fn update_notice(&mut self, ui: &mut egui::Ui) {
        use crate::sparkle::State;
        if self.uses_sparkle() {
            let (text, label) = match self.sparkle {
                State::Available => (tr("An update is available."), tr("Check now")),
                State::Downloading => (tr("Downloading…"), tr("Check now")),
                State::Ready => (tr("The update is ready to install."), tr("Install now")),
                State::Scheduled => (tr("The update will install when you quit."), tr("Install now")),
                _ => {
                    self.highlights_notice(ui);
                    return;
                }
            };
            egui::Panel::bottom("sparkle notice").frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 6))).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(text);
                    if self.sparkle == State::Downloading {
                        ui.spinner();
                    } else if ui.add_enabled(self.install_allowed(), egui::Button::new(label)).clicked() {
                        self.open_update_window();
                    }
                });
            });
            return;
        }
        let Some(version) = self.pending_update() else {
            self.highlights_notice(ui);
            return;
        };
        let ready = self.ready_to_install(&version);
        let scheduled = ready && self.settings.update_mode == UpdateMode::OnQuit;
        let failed = self.install_failure.as_ref().is_some_and(|(v, _)| v == &version);
        let c = theme::of(ui);
        let installed = self.installed_update.as_ref().is_some_and(|(installed, _)| *installed == version);
        let progress = self.install_progress();
        let can_install = self.install_allowed();
        let offers = offers_install(&version);
        let hint = manual_update_hint();
        let (mut download, mut dismiss, mut install, mut restart) = (false, false, false, false);
        let frame = egui::Frame::new().fill(c.subtle_bg).inner_margin(egui::Margin::symmetric(14, 5));
        egui::Panel::bottom("update_notice").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::CLOUD_ARROW_DOWN).color(c.accent));
                let text = match (&progress, installed, hint) {
                    (Some((_, stage)), _, _) => tr_fmt!("NiceGit {version}: {stage}", version = version, stage = stage),
                    (None, true, _) => tr_fmt!("NiceGit {version} is installed.", version = version),
                    (None, false, _) if scheduled => tr_fmt!("NiceGit {version} will install when you quit.", version = version),
                    (None, false, _) if ready => tr_fmt!("NiceGit {version} is ready to install.", version = version),
                    (None, false, _) if failed => tr_fmt!("NiceGit {version} could not be installed", version = version),
                    (None, false, Some(hint)) => tr_fmt!("NiceGit {version} is available. {hint}", version = version, hint = hint),
                    (None, false, None) => tr_fmt!("NiceGit {version} is available", version = version),
                };
                ui.label(text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    dismiss = if scheduled {
                        ui.button(tr("Skip this version")).clicked()
                    } else {
                        widgets::icon_button(ui, icon::X, tr("Dismiss"), true).clicked()
                    };
                    if installed {
                        restart = ui.button(tr("Restart NiceGit")).clicked();
                    } else if progress.is_some() {
                        ui.spinner();
                    } else {
                        // A copy that can replace itself installs; only one that cannot is sent to
                        // the releases page.
                        if offers {
                            install = ui
                                .add_enabled(
                                    can_install,
                                    egui::Button::new(if ready { tr("Install now") } else { tr("Download and install") }),
                                )
                                .clicked();
                        } else {
                            download = ui.button(tr("Download")).on_hover_text(RELEASES_PAGE).clicked();
                        }
                    }
                });
            });
        });
        if download {
            crate::ui::changes::open_url(RELEASES_PAGE);
        }
        if dismiss {
            self.settings.dismissed_update = Some(version.clone());
        }
        if install {
            self.open_install_dialog(&version);
        }
        if restart {
            self.restart_after_install(ui.ctx());
        }
    }

    /// The Check now button, which opens the Check for updates window, and what the latest check
    /// the person asked for found.
    pub fn update_check_controls(&mut self, ui: &mut egui::Ui) {
        let c = theme::of(ui);
        let checking = self.update_check.is_some();
        let can_install = self.install_allowed();
        let (mut download, mut restart) = (false, false);
        let mut install_version = None;
        ui.horizontal_wrapped(|ui| {
            // A manual check still follows the selected download policy.
            if ui.add_enabled(!checking, egui::Button::new(tr("Check now"))).clicked() {
                self.open_update_window();
            }
            if ui.link(tr("What’s New")).clicked() {
                self.open_highlights();
            }
            if self.uses_sparkle() {
                ui.label(RichText::new("Sparkle").small().color(c.muted));
                return;
            }
            match self.update_status.clone() {
                Some(UpdateStatus::Checking) => {
                    ui.spinner();
                    ui.label(RichText::new(tr("Checking…")).color(c.muted));
                }
                Some(UpdateStatus::UpToDate) => {
                    ui.label(RichText::new(tr("NiceGit is up to date.")).color(c.muted));
                }
                Some(UpdateStatus::Available(version)) => {
                    let installed = self.installed_update.as_ref().is_some_and(|(installed, _)| *installed == version);
                    if let Some((_, stage)) = self.install_progress() {
                        ui.spinner();
                        ui.label(RichText::new(tr_fmt!("NiceGit {version}: {stage}", version = version, stage = stage)).color(c.muted));
                    } else if installed {
                        ui.label(tr_fmt!("NiceGit {version} is installed.", version = version));
                        restart = ui.button(tr("Restart NiceGit")).clicked();
                    } else {
                        let ready = self.ready_to_install(&version);
                        ui.label(if ready {
                            tr_fmt!("NiceGit {version} is ready to install.", version = version)
                        } else {
                            tr_fmt!("NiceGit {version} is available.", version = version)
                        });
                        if !offers_install(&version) {
                            download = ui.button(tr("Download")).on_hover_text(RELEASES_PAGE).clicked();
                        } else if ui
                            .add_enabled(can_install, egui::Button::new(if ready { tr("Install now") } else { tr("Download and install") }))
                            .clicked()
                        {
                            install_version = Some(version);
                        }
                    }
                }
                Some(UpdateStatus::Failed(reason)) => {
                    ui.label(RichText::new(tr_fmt!("Could not check: {reason}", reason = reason)).color(c.warning));
                }
                None => {}
            }
        });
        if download {
            crate::ui::changes::open_url(RELEASES_PAGE);
        }
        if let Some(version) = install_version {
            self.open_install_dialog(&version);
        }
        if restart {
            self.restart_after_install(ui.ctx());
        }
    }
}

/// What the Check for updates window shows.
enum UpdateView {
    Checking,
    UpToDate,
    CheckFailed(String),
    Installing {
        version: String,
        stage: &'static str,
    },
    Installed(String),
    InstallFailed {
        version: String,
        reason: String,
    },
    Available(String),
    /// An explicit install is blocked by an active operation or edit.
    Waiting {
        version: String,
        reason: &'static str,
    },
    /// A version this copy cannot install itself, such as one Homebrew manages.
    DownloadOnly(String),
}

impl NiceGitApp {
    fn update_view(&self) -> UpdateView {
        if let Some((version, stage)) = self.install_progress() {
            return UpdateView::Installing { version, stage };
        }
        if let Some((version, _)) = &self.installed_update {
            return UpdateView::Installed(version.clone());
        }
        match self.update_status.clone() {
            None | Some(UpdateStatus::Checking) => UpdateView::Checking,
            Some(UpdateStatus::UpToDate) => UpdateView::UpToDate,
            Some(UpdateStatus::Failed(reason)) => UpdateView::CheckFailed(reason),
            Some(UpdateStatus::Available(version)) => {
                if let Some((failed, reason)) = self.install_failure.clone().filter(|(failed, _)| *failed == version) {
                    UpdateView::InstallFailed { version: failed, reason }
                } else if !offers_install(&version) {
                    UpdateView::DownloadOnly(version)
                } else if self.has_unsaved_editor() {
                    UpdateView::Waiting { version, reason: tr("Save your edits before installing.") }
                } else if self.busy.is_some() {
                    UpdateView::Waiting { version, reason: tr("Wait for the current action to finish.") }
                } else {
                    UpdateView::Available(version)
                }
            }
        }
    }

    /// Checking never implies permission for an immediate install.
    pub fn update_window(&mut self, ctx: &egui::Context) {
        if self.update_window.is_none() {
            return;
        }
        let mut install_now = None;
        let view = self.update_view();
        let (mut close, mut restart, mut retry_check, mut retry_install, mut download) = (false, false, false, false, false);
        let modal = crate::ui::windows::modal(ctx, egui::Id::unique("update-window"), |ui| {
            ui.set_width(400.0);
            let c = theme::of(ui);
            let pose = match view {
                UpdateView::UpToDate | UpdateView::Installed(_) => Pose::Cheer,
                UpdateView::Checking => Pose::Wave,
                _ => Pose::Point,
            };
            ui.vertical_centered(|ui| {
                self.sprig_picture(ui, pose, 72.0);
                ui.add_space(6.0);
                let heading = |ui: &mut egui::Ui, text: String| ui.label(RichText::new(text).size(17.0).strong());
                let note = |ui: &mut egui::Ui, text: String, color: egui::Color32| ui.label(RichText::new(text).color(color));
                match &view {
                    UpdateView::Checking => {
                        heading(ui, tr("Checking for updates…").into());
                        ui.add_space(4.0);
                        ui.spinner();
                    }
                    UpdateView::UpToDate => {
                        heading(ui, tr("NiceGit is up to date.").into());
                        note(ui, tr_fmt!("You have the latest version, {version}.", version = CURRENT_VERSION), c.muted);
                    }
                    UpdateView::CheckFailed(reason) => {
                        heading(ui, tr("Could not check for updates").into());
                        note(ui, reason.clone(), c.warning);
                    }
                    UpdateView::Installing { version, stage } => {
                        heading(
                            ui,
                            if self.downloading() {
                                tr_fmt!("Downloading NiceGit {version}", version = version)
                            } else {
                                tr_fmt!("Installing NiceGit {version}", version = version)
                            },
                        );
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(*stage).color(c.muted));
                        });
                        if !self.downloading() {
                            note(ui, tr("You can keep working while it installs.").into(), c.muted);
                        }
                    }
                    UpdateView::Installed(version) => {
                        heading(ui, tr_fmt!("NiceGit {version} is installed.", version = version));
                        note(ui, tr("Restart NiceGit to use it.").into(), c.muted);
                    }
                    UpdateView::InstallFailed { version, reason } => {
                        heading(ui, tr_fmt!("NiceGit {version} could not be installed", version = version));
                        note(ui, reason.clone(), c.warning);
                    }
                    UpdateView::Available(version) => {
                        heading(
                            ui,
                            if self.ready_to_install(version) {
                                tr_fmt!("NiceGit {version} is ready to install.", version = version)
                            } else {
                                tr_fmt!("NiceGit {version} is available.", version = version)
                            },
                        );
                        if self.ready_to_install(version) && self.settings.update_mode == UpdateMode::OnQuit {
                            note(ui, tr_fmt!("NiceGit {version} will install when you quit.", version = version), c.muted);
                        }
                    }
                    UpdateView::Waiting { version, reason } => {
                        heading(ui, tr_fmt!("NiceGit {version} is available.", version = version));
                        note(ui, (*reason).into(), c.muted);
                    }
                    UpdateView::DownloadOnly(version) => {
                        heading(ui, tr_fmt!("NiceGit {version} is available.", version = version));
                        let hint = manual_update_hint().unwrap_or(tr("Download it from the releases page."));
                        note(ui, hint.into(), c.muted);
                    }
                }
            });
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &view {
                UpdateView::Installed(_) => {
                    restart = widgets::primary_button(ui, tr("Restart NiceGit"), true).clicked();
                    close = ui.button(tr("Later")).clicked();
                }
                UpdateView::Available(version) => {
                    let label = if self.ready_to_install(version) { tr("Install now") } else { tr("Download and install") };
                    if widgets::primary_button(ui, label, self.install_allowed()).clicked() {
                        install_now = Some(version.clone());
                    }
                    close = ui.button(tr("Later")).clicked();
                }
                UpdateView::Installing { .. } => close = ui.button(tr("Hide")).clicked(),
                UpdateView::CheckFailed(_) => {
                    retry_check = widgets::primary_button(ui, tr("Try again"), true).clicked();
                    close = ui.button(tr("Close")).clicked();
                }
                UpdateView::InstallFailed { .. } => {
                    retry_install = widgets::primary_button(ui, tr("Try again"), true).clicked();
                    download = ui.button(tr("Download")).on_hover_text(RELEASES_PAGE).clicked();
                    close = ui.button(tr("Close")).clicked();
                }
                UpdateView::DownloadOnly(_) => {
                    download = widgets::primary_button(ui, tr("Download"), true).on_hover_text(RELEASES_PAGE).clicked();
                    close = ui.button(tr("Close")).clicked();
                }
                UpdateView::UpToDate => close = widgets::primary_button(ui, tr("OK"), true).clicked(),
                UpdateView::Checking | UpdateView::Waiting { .. } => close = ui.button(tr("Close")).clicked(),
            });
        });
        // Closing the window leaves an install running; the notice along the bottom follows it.
        if close || modal.should_close() {
            self.update_window = None;
        }
        if retry_check {
            self.start_update_check(true);
        }
        if retry_install {
            self.install_failure = None;
            if self.settings.update_mode == UpdateMode::Notify || !self.settings.check_for_updates {
                if let Some(UpdateStatus::Available(version)) = &self.update_status {
                    install_now = Some(version.clone());
                }
            }
        }
        if let Some(version) = install_now {
            self.start_install(version);
        }
        if download {
            crate::ui::changes::open_url(RELEASES_PAGE);
        }
        if restart {
            self.restart_after_install(ctx);
        }
        // Each stage of an install changes on a background thread, so the window looks again soon.
        if matches!(view, UpdateView::Checking | UpdateView::Installing { .. } | UpdateView::Waiting { .. }) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

impl NiceGitApp {
    pub(super) fn update_preferences(&mut self, ui: &mut egui::Ui) {
        let c = super::reading_colors(ui);
        let enabled = self.settings.check_for_updates;
        let previous = self.settings.update_mode;
        let managed = manual_update_hint();
        ui.horizontal_wrapped(|ui| {
            widgets::checkbox(ui, true, &mut self.settings.check_for_updates, tr("Check for new versions"));
            if self.settings.check_for_updates && managed.is_none() {
                let options = [
                    (UpdateMode::Notify, tr("Notify me")),
                    (UpdateMode::Download, tr("Automatically download")),
                    (UpdateMode::OnQuit, tr("Automatically install on quit")),
                ];
                let selected = options.iter().find(|(mode, _)| *mode == self.settings.update_mode).unwrap().1;
                egui::ComboBox::from_id_salt("automatic updates")
                    .selected_text(selected)
                    .width(260.)
                    .show_ui(ui, |ui| {
                        for (mode, label) in options {
                            if ui.selectable_value(&mut self.settings.update_mode, mode, label).changed() {
                                self.install_failure = None;
                                self.settings.dismissed_update = None;
                            }
                        }
                    })
                    .response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, tr("Update preference")));
            }
        });
        if self.uses_sparkle() && (enabled != self.settings.check_for_updates || previous != self.settings.update_mode) {
            self.sync_sparkle(false);
        }
        if !enabled && self.settings.check_for_updates {
            self.settings.dismissed_update = None;
            self.install_failure = None;
            self.start_update_check(false);
        }
        let detail = if !self.settings.check_for_updates {
            tr("Automatic checks are off. You can still check manually.")
        } else if let Some(hint) = managed {
            hint
        } else if self.sparkle == crate::sparkle::State::Unavailable || !offers_install(CURRENT_VERSION) {
            tr("This copy can check for updates. Install them from the releases page.")
        } else {
            match self.settings.update_mode {
                UpdateMode::Notify => tr("Check daily and ask before downloading an update."),
                UpdateMode::Download => tr("Download updates in the background. You choose when to install."),
                UpdateMode::OnQuit => tr("Download updates in the background and install them when you quit NiceGit."),
            }
        };
        ui.label(RichText::new(detail).small().color(c.muted));
        self.update_check_controls(ui);
    }
}
