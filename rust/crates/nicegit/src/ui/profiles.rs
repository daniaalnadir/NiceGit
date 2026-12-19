//! Profiles: each has its own repository tabs and the name and email its commits are made with,
//! such as Work and Personal. Switching saves the open tabs to the profile being left and opens
//! the other's. Commits NiceGit makes in a profile's repositories carry the profile's identity,
//! given to Git as command-line configuration (see `runner::replace_profile_identities`), so no
//! repository's settings change.

use std::path::PathBuf;

use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::runner::{replace_profile_identities, ProfileIdentity};

use crate::app::NiceGitApp;
use crate::i18n::{tr, tr_count, tr_fmt};
use crate::settings::Profile;
use crate::tools::widgets;

/// The Profiles window's form, for a new profile or for changing one.
#[derive(Clone, Debug, Default)]
pub struct ProfileForm {
    /// The profile being changed, by its name when the form opened; None for a new profile.
    pub editing: Option<String>,
    pub name: String,
    pub author_name: String,
    pub author_email: String,
    pub signing_key: String,
    /// For a new profile, whether it starts with the tabs open now.
    pub start_with_tabs: bool,
    pub error: Option<String>,
    /// Whether the form is shown.
    pub open: bool,
}

/// Why the form's values can't be saved, or None when they can. `current` is the edited
/// profile's name, which it may keep.
fn form_problem(form: &ProfileForm, profiles: &[Profile]) -> Option<String> {
    let name = form.name.trim();
    if name.is_empty() {
        return Some(tr("Give the profile a name, such as Work or Personal.").to_string());
    }
    if form.editing.as_deref() != Some(name) && profiles.iter().any(|profile| profile.name == name) {
        return Some(tr("Another profile already has this name.").to_string());
    }
    let email = form.author_email.trim();
    if !email.is_empty() && !email.contains('@') {
        return Some(tr("Enter an email address with an @, or leave it empty.").to_string());
    }
    None
}

impl NiceGitApp {
    /// The profile in use, if any.
    pub fn active_profile(&self) -> Option<&Profile> {
        let name = self.settings.active_profile.as_deref()?;
        self.settings.profiles.iter().find(|profile| profile.name == name)
    }

    /// Gives Git the active profile's identity for each open tab, when the identity or the tabs
    /// have changed since last time, and reads the shown identity again if it changed. Run before
    /// a tab's first read and once a frame, so every command in a tab uses the profile's identity.
    pub fn sync_profile_identity(&mut self) {
        let identity = self.active_profile().and_then(Profile::identity);
        let paths: Vec<PathBuf> = self.repos.iter().map(|repo| repo.path.clone()).collect();
        let wanted = (identity.clone(), paths.clone());
        if self.profile_applied.as_ref() == Some(&wanted) {
            return;
        }
        let identity_changed = self.profile_applied.as_ref().map(|(applied, _)| applied) != Some(&identity);
        let first = self.profile_applied.is_none();
        // Entries for this window's tabs are replaced, including any the start-up read made.
        let mut previous = std::mem::take(&mut self.profile_folders);
        previous.extend(paths.iter().cloned());
        let folders: Vec<(PathBuf, ProfileIdentity)> = match &identity {
            Some(identity) => paths.iter().map(|path| (path.clone(), identity.clone())).collect(),
            None => Vec::new(),
        };
        self.profile_folders = folders.iter().map(|(path, _)| path.clone()).collect();
        replace_profile_identities(&previous, folders);
        self.profile_applied = Some(wanted);
        if identity_changed && !first {
            // Shells started with the old settings end; the terminal starts new ones when shown.
            if self.terminal.take().is_some() {
                self.notify(tr("The terminal was restarted so its commits use the profile's settings."), false);
            }
            for index in 0..self.repos.len() {
                if self.repos[index].snapshot.is_some() {
                    self.start_identity_read(index);
                }
            }
        }
    }

    /// Records the open tabs in the profile in use, or in the tabs kept for no profile, so each
    /// profile reopens its own tabs whichever one the app was closed in.
    pub fn keep_tabs_in_profile(&mut self) {
        let open: Vec<PathBuf> = self.repos.iter().map(|repo| repo.path.clone()).collect();
        let active = self.active;
        match self.settings.active_profile.clone() {
            Some(current) => {
                if let Some(profile) = self.settings.profiles.iter_mut().find(|profile| profile.name == current) {
                    profile.repositories = open;
                    profile.active = active;
                }
            }
            None => self.settings.tabs_without_profile = open,
        }
    }

    /// Makes the name and email given on the first run the Default profile, which is put in use with
    /// the tabs open now. A Default profile from an earlier run takes the new name and email.
    pub fn make_default_profile(&mut self, author_name: &str, author_email: &str) {
        let name = tr("Default").to_string();
        if let Some(profile) = self.settings.profiles.iter_mut().find(|profile| profile.name == name) {
            profile.author_name = author_name.trim().to_string();
            profile.author_email = author_email.trim().to_string();
        } else {
            self.settings.profiles.insert(
                0,
                Profile {
                    name: name.clone(),
                    author_name: author_name.trim().to_string(),
                    author_email: author_email.trim().to_string(),
                    signing_key: None,
                    repositories: self.repos.iter().map(|repo| repo.path.clone()).collect(),
                    active: self.active,
                },
            );
        }
        if self.settings.active_profile.is_none() {
            self.settings.active_profile = Some(name);
        }
        self.sync_profile_identity();
    }

    /// Switches to the profile named `name`, or to no profile. The open tabs are saved to the
    /// profile being left, then the other profile's tabs open. Refused while an action runs or the
    /// editor has unsaved text, as closing a tab is.
    pub fn switch_profile(&mut self, name: Option<String>) {
        if self.busy.is_some() || self.settings.active_profile == name {
            return;
        }
        if self.has_unsaved_editor() {
            self.notify(tr("Save or close the file you are editing first."), true);
            return;
        }
        let Some(target) = (match &name {
            Some(name) => self.settings.profiles.iter().find(|profile| &profile.name == name).map(|p| (p.repositories.clone(), p.active)),
            None => Some((self.settings.tabs_without_profile.clone(), 0)),
        }) else {
            return;
        };
        self.save_draft();
        // The tabs open now belong to the profile being left.
        self.keep_tabs_in_profile();
        self.tools.clear();
        self.repos.clear();
        self.active = 0;
        self.settings.active_profile = name.clone();
        self.sync_profile_identity();
        let (repositories, active) = target;
        let missing: Vec<String> = repositories.iter().filter(|path| !path.exists()).map(|path| path.display().to_string()).collect();
        for path in repositories.into_iter().filter(|path| path.exists()) {
            self.open(path);
        }
        if active < self.repos.len() && active != self.active {
            self.switch_to(active);
        }
        let label = name.clone().unwrap_or_else(|| tr("No profile").to_string());
        if missing.is_empty() {
            self.notify(tr_fmt!("Switched to {profile}.", profile = label), false);
        } else {
            self.notify(
                tr_fmt!(
                    "Switched to {profile}. {missing} did not open: {list}.",
                    profile = label,
                    missing = tr_count("{count} missing folder", "{count} missing folders", missing.len()),
                    list = missing.join("; ")
                ),
                true,
            );
        }
    }

    /// Saves the Profiles window's form: a new profile, which becomes the one in use, or changes to
    /// an existing one.
    fn save_profile_form(&mut self) {
        let form = self.profile_form.clone();
        if let Some(problem) = form_problem(&form, &self.settings.profiles) {
            self.profile_form.error = Some(problem);
            return;
        }
        let name = form.name.trim().to_string();
        match &form.editing {
            Some(old) => {
                if let Some(profile) = self.settings.profiles.iter_mut().find(|profile| &profile.name == old) {
                    profile.name = name.clone();
                    profile.author_name = form.author_name.trim().to_string();
                    profile.author_email = form.author_email.trim().to_string();
                    profile.signing_key = signing_key(&form.signing_key);
                }
                if self.settings.active_profile.as_deref() == Some(old.as_str()) {
                    self.settings.active_profile = Some(name.clone());
                }
                self.profile_form = ProfileForm::default();
                self.sync_profile_identity();
                self.notify(tr_fmt!("Saved profile {profile}.", profile = name), false);
            }
            None => {
                let repositories: Vec<PathBuf> =
                    if form.start_with_tabs { self.repos.iter().map(|repo| repo.path.clone()).collect() } else { Vec::new() };
                let active = if form.start_with_tabs { self.active } else { 0 };
                self.settings.profiles.push(Profile {
                    name: name.clone(),
                    author_name: form.author_name.trim().to_string(),
                    author_email: form.author_email.trim().to_string(),
                    signing_key: signing_key(&form.signing_key),
                    repositories,
                    active,
                });
                self.profile_form = ProfileForm::default();
                self.show_profiles = false;
                self.switch_profile(Some(name));
            }
        }
    }

    /// Opens the Profiles window with a form for a new profile, prefilled with the identity the
    /// active repository's commits use now.
    pub fn start_new_profile(&mut self) {
        let (author_name, author_email) = self.repo().and_then(|repo| repo.identity.clone()).unwrap_or_default();
        self.profile_form =
            ProfileForm { author_name, author_email, start_with_tabs: !self.repos.is_empty(), open: true, ..ProfileForm::default() };
        self.show_profiles = true;
    }

    /// Removes a profile. Removing the one in use switches to no profile first, which keeps its
    /// tabs open. Folders on disk are not changed.
    fn delete_profile(&mut self, name: &str) {
        if self.settings.active_profile.as_deref() == Some(name) {
            // Its tabs stay open as the tabs without a profile.
            let open_now: Vec<PathBuf> = self.repos.iter().map(|repo| repo.path.clone()).collect();
            self.settings.active_profile = None;
            self.settings.tabs_without_profile = open_now;
            self.sync_profile_identity();
        }
        self.settings.profiles.retain(|profile| profile.name != name);
        if self.profile_form.editing.as_deref() == Some(name) {
            self.profile_form = ProfileForm::default();
        }
        self.profile_delete = None;
        self.notify(tr_fmt!("Deleted profile {profile}. Its repositories are unchanged.", profile = name), false);
    }

    /// The profile picker at the top of the repositories column.
    pub fn profile_picker(&mut self, ui: &mut Ui) {
        let label = self.settings.active_profile.clone().unwrap_or_else(|| tr("No profile").to_string());
        let mut choose: Option<Option<String>> = None;
        let mut new = false;
        let mut manage = false;
        let idle = self.busy.is_none();
        // Drawn like the toolbar's Repository and Branch pickers beside it: a caption above the
        // current choice.
        let c = crate::theme::of(ui);
        let button = ui
            .vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(tr("Profile")).small().color(c.muted));
                let text = RichText::new(format!("{}  {label} {}", icon::USER_CIRCLE, icon::CARET_DOWN)).color(c.accent).strong();
                ui.add(egui::Button::new(text))
            })
            .inner
            .on_hover_text(tr("Profile: its own tabs, and the name and email its commits use"));
        let name = tr_fmt!("Profile: {profile}", profile = label);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        egui::Popup::menu(&button).show(|ui| {
            ui.set_min_width(240.0);
            let none_selected = self.settings.active_profile.is_none();
            if ui.add_enabled(idle, egui::Button::selectable(none_selected, tr("No profile"))).clicked() && !none_selected {
                choose = Some(None);
                ui.close();
            }
            for profile in &self.settings.profiles {
                let selected = self.settings.active_profile.as_deref() == Some(profile.name.as_str());
                let mut hover = repository_count_text(profile.repositories.len());
                if let Some(identity) = profile.identity() {
                    hover = format!("{} <{}> · {hover}", identity.name, identity.email);
                }
                let response = ui.add_enabled(idle, egui::Button::selectable(selected, &profile.name)).on_hover_text(hover);
                if response.clicked() && !selected {
                    choose = Some(Some(profile.name.clone()));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(format!("{}  {}", icon::PLUS, tr("New profile…"))).clicked() {
                new = true;
                ui.close();
            }
            if ui.button(format!("{}  {}", icon::GEAR_SIX, tr("Manage profiles…"))).clicked() {
                manage = true;
                ui.close();
            }
        });
        if let Some(name) = choose {
            self.switch_profile(name);
        }
        if new {
            self.start_new_profile();
        }
        if manage {
            self.show_profiles = true;
        }
    }

    /// The Profiles window: each profile with its identity, to edit, use or delete, and the form
    /// for a new profile.
    pub fn profiles_window(&mut self, ctx: &egui::Context) {
        if !self.show_profiles {
            return;
        }
        let mut open = true;
        let mut switch: Option<String> = None;
        let mut edit: Option<Profile> = None;
        let mut delete: Option<String> = None;
        let mut save = false;
        let mut new = false;
        egui::Window::new(tr("Profiles")).frame(super::windows::frame(ctx)).open(&mut open).collapsible(false)
            .resizable(false)
            .default_width(616.0)
            .max_height((ctx.content_rect().height() - 100.0).max(240.0))
            .vscroll(!self.settings.profiles.is_empty() || self.profile_form.open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
            super::reading_style(ui);
            let c = super::reading_colors(ui);
            ui.label(
                RichText::new(tr(
                    "Each profile has its own open tabs and the name and email its commits are made with. Your repositories' own settings don't change.",
                ))
                .color(c.muted),
            );
            ui.add_space(8.0);
            if self.settings.profiles.is_empty() {
                ui.label(RichText::new(tr("No profiles yet.")).color(c.muted));
            }
            for profile in &self.settings.profiles {
                let active = self.settings.active_profile.as_deref() == Some(profile.name.as_str());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&profile.name).strong());
                    if active {
                        ui.label(RichText::new(tr("In use")).small().color(c.accent));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.profile_delete.as_deref() == Some(profile.name.as_str()) {
                            if widgets::danger_button(ui, tr("Delete profile"), true).clicked() {
                                delete = Some(profile.name.clone());
                            }
                        } else if ui.button(tr("Delete…")).clicked() {
                            self.profile_delete = Some(profile.name.clone());
                        }
                        if ui.button(tr("Edit")).clicked() {
                            edit = Some(profile.clone());
                        }
                        if !active && ui.add_enabled(self.busy.is_none(), egui::Button::new(tr("Use"))).clicked() {
                            switch = Some(profile.name.clone());
                        }
                    });
                });
                let who = match profile.identity() {
                    Some(identity) => format!("{} <{}>", identity.name, identity.email),
                    None => tr("Commits use each repository's own name and email").to_string(),
                };
                ui.label(RichText::new(format!("{who} · {}", repository_count_text(profile.repositories.len()))).small().color(c.muted));
                if self.profile_delete.as_deref() == Some(profile.name.as_str()) {
                    ui.label(
                        RichText::new(tr("Deleting forgets this profile's tabs and identity. Your repositories and their files stay as they are."))
                            .small()
                            .color(c.warning),
                    );
                }
                ui.add_space(6.0);
            }
            ui.separator();
            if self.profile_form.open {
                let heading = if self.profile_form.editing.is_some() { tr("Edit profile") } else { tr("New profile") };
                ui.label(RichText::new(heading).strong());
                ui.add_space(4.0);
                let form = &mut self.profile_form;
                let mut changed = false;
                egui::Grid::new("profile-form").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    let label = ui.label(tr("Profile name"));
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut form.name).hint_text(tr("Work")).desired_width(260.0))
                        .labelled_by(label.id)
                        .changed();
                    ui.end_row();
                    let label = ui.label(tr("Name"));
                    changed |= ui.add(egui::TextEdit::singleline(&mut form.author_name).desired_width(260.0)).labelled_by(label.id).changed();
                    ui.end_row();
                    let label = ui.label(tr("Email"));
                    changed |= ui.add(egui::TextEdit::singleline(&mut form.author_email).desired_width(260.0)).labelled_by(label.id).changed();
                    ui.end_row();
                    let label = ui.label(tr("Signing key"));
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut form.signing_key).hint_text(tr("Optional")).desired_width(260.0))
                        .labelled_by(label.id)
                        .changed();
                    ui.end_row();
                });
                if changed {
                    form.error = None;
                }
                ui.label(RichText::new(tr(
                        "Commits made in this profile's repositories, including in the terminal, use this name and email. With a signing key, they are signed too.",
                    )).small().color(c.muted));
                if form.editing.is_none() {
                    ui.checkbox(&mut form.start_with_tabs, tr("Start with the tabs open now"));
                }
                if let Some(error) = &form.error {
                    ui.label(RichText::new(error).color(c.danger));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let text = if form.editing.is_some() { tr("Save profile") } else { tr("Create profile") };
                    if widgets::primary_button(ui, text, true).clicked() {
                        save = true;
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        *form = ProfileForm::default();
                    }
                });
            } else if ui.button(format!("{}  {}", icon::PLUS, tr("New profile…"))).clicked() {
                new = true;
            }
        });
        if !open {
            self.show_profiles = false;
            self.profile_form = ProfileForm::default();
            self.profile_delete = None;
        }
        if let Some(profile) = edit {
            self.profile_form = ProfileForm {
                editing: Some(profile.name.clone()),
                name: profile.name,
                author_name: profile.author_name,
                author_email: profile.author_email,
                signing_key: profile.signing_key.unwrap_or_default(),
                open: true,
                ..ProfileForm::default()
            };
        }
        if new {
            self.start_new_profile();
        }
        if save {
            self.save_profile_form();
        }
        if let Some(name) = delete {
            self.delete_profile(&name);
        }
        if let Some(name) = switch {
            self.switch_profile(Some(name));
        }
    }
}

/// A signing key typed in the form, or None when it is blank.
fn signing_key(text: &str) -> Option<String> {
    Some(text.trim().to_string()).filter(|key| !key.is_empty())
}

fn repository_count_text(count: usize) -> String {
    tr_count("{count} tab", "{count} tabs", count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile { name: name.into(), ..Profile::default() }
    }

    #[test]
    fn a_profile_needs_a_unique_name_and_a_real_email_if_any() {
        let profiles = [profile("Work")];
        let form = |name: &str, email: &str, editing: Option<&str>| ProfileForm {
            name: name.into(),
            author_email: email.into(),
            editing: editing.map(str::to_string),
            ..ProfileForm::default()
        };
        assert!(form_problem(&form(" ", "", None), &profiles).is_some());
        assert!(form_problem(&form("Work", "", None), &profiles).is_some(), "a second Work is refused");
        assert!(form_problem(&form("Work", "", Some("Work")), &profiles).is_none(), "an edit keeps its own name");
        assert!(form_problem(&form("Personal", "me.example.com", None), &profiles).is_some());
        assert!(form_problem(&form("Personal", "", None), &profiles).is_none(), "an empty email keeps each repository's own");
        assert!(form_problem(&form("Personal", "me@example.com", None), &profiles).is_none());
    }
}
