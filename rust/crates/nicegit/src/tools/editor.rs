//! A simple editor for working files. While it holds unsaved text, the app refuses Git
//! operations that could rewrite working files, and it will not overwrite a file that
//! changed on disk since it was opened.

use crate::i18n::{tr, tr_fmt};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use egui::RichText;
use egui_phosphor::regular as icon;
use nicegit_core::{refused_symlink, safe_target};

use crate::theme;
use crate::tools::{widgets, Ctx, ToolWindow};

/// Files larger than this are too large to open in the editor.
const MAX_EDIT_BYTES: u64 = 10 * 1024 * 1024;

pub struct EditorWindow {
    root: PathBuf,
    path: String,
    text: String,
    saved: String,
    modified: Option<SystemTime>,
    error: Option<String>,
    loaded: bool,
    close: bool,
}

impl EditorWindow {
    pub fn new(root: PathBuf, path: String) -> Self {
        let mut editor =
            Self { root, path, text: String::new(), saved: String::new(), modified: None, error: None, loaded: false, close: false };
        editor.load();
        editor
    }

    /// Pre-fill a draft through the normal editor, which still checks the file on Save.
    pub fn release_draft(root: PathBuf, path: String, version: &str, notes: Option<&str>) -> Result<Self, String> {
        let mut editor = Self::new(root, path);
        if let Some(err) = &editor.error {
            return Err(err.clone());
        }
        if version.trim().is_empty() || version.contains(['\n', '\r']) {
            return Err("Choose a version first.".into());
        }
        let newline = if editor.text.contains("\r\n") { "\r\n" } else { "\n" };
        if let Some(notes) = notes {
            let body = notes.trim().replace("\r\n", "\n").replace('\n', newline);
            let header = format!("## {version}");
            if body.is_empty() || editor.text.lines().any(|s| s == header) {
                return Err("Add notes and choose a new version.".into());
            }
            let insert = editor.text.find("\n## ").map(|pos| pos + 1).unwrap_or(0);
            editor.text.insert_str(insert, &format!("{header}{newline}{newline}{body}{newline}{newline}"));
        } else {
            let name = Path::new(&editor.path).file_name().and_then(|s| s.to_str()).unwrap_or_default();
            let value = version.trim_start_matches('v');
            if !value.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)) || value.is_empty() {
                return Err("Invalid version".into());
            }
            let mut section = "";
            let mut at = 0;
            let mut range = None;
            for line in editor.text.split_inclusive('\n') {
                let trimmed = line.trim();
                if trimmed.starts_with('[') {
                    section = trimmed;
                }
                let candidate = match name {
                    "Cargo.toml" if matches!(section, "[package]" | "[workspace.package]") => {
                        trimmed.split_once('=').filter(|(key, _)| key.trim() == "version").map(|(_, v)| v)
                    }
                    "package.json" => trimmed.split_once(':').filter(|(key, _)| key.trim() == "\"version\"").map(|(_, v)| v),
                    _ => None,
                };
                if let Some(entry) = candidate {
                    if let Some((_, tail)) = entry.split_once('"') {
                        if let Some((old, _)) = tail.split_once('"') {
                            if range.is_some() {
                                return Err("Multiple version fields. Edit the file manually.".into());
                            }
                            let start = at + line.trim_end().len() - tail.len();
                            range = Some(start..start + old.len());
                        }
                    }
                }
                at += line.len();
            }
            if name == "VERSION" && editor.text.lines().count() <= 1 {
                editor.text = format!("{value}{newline}");
            } else if let Some(range) = range {
                editor.text.replace_range(range, value);
            } else {
                return Err("Choose a Cargo.toml, package.json or VERSION file with a version field.".into());
            }
        }
        Ok(editor)
    }

    fn load(&mut self) {
        match open_text(&self.root, &self.path) {
            Ok(opened) => {
                self.text = opened.text.clone();
                self.saved = opened.text;
                self.modified = opened.modified;
                self.error = None;
                self.loaded = true;
            }
            Err(message) => self.error = Some(message),
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.modified = save_text(&self.root, &self.path, &self.text, self.modified)?;
        self.saved = self.text.clone();
        Ok(())
    }
}

/// A working file as the editor opened it: its text and when it was last changed on disk.
struct OpenedText {
    text: String,
    modified: Option<SystemTime>,
}

/// The working file for `path`, refused when any part of it is a symbolic link. A new file is fine.
fn working_file(root: &Path, path: &str) -> Result<PathBuf, String> {
    safe_target(root, Path::new(path)).map_err(|error| match refused_symlink(&error) {
        Some(_) => tr_fmt!("{path} is a symbolic link, so NiceGit will not write through it.", path = path),
        None => error.to_string(),
    })
}

/// Reads a working file for editing. A symbolic link is refused, and at most `MAX_EDIT_BYTES` are
/// read, so a huge file cannot fill memory.
fn open_text(root: &Path, path: &str) -> Result<OpenedText, String> {
    let file = working_file(root, path)?;
    let metadata = std::fs::metadata(&file).map_err(|error| error.to_string())?;
    if metadata.len() > MAX_EDIT_BYTES {
        return Err(tr("This file is too large to edit here (over 10 MB).").into());
    }
    let handle = std::fs::File::open(&file).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    handle.take(MAX_EDIT_BYTES + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_EDIT_BYTES {
        return Err(tr("This file is too large to edit here (over 10 MB).").into());
    }
    let text = String::from_utf8(bytes).map_err(|_| tr("This file is not UTF-8 text, so it cannot be edited here.").to_string())?;
    Ok(OpenedText { text, modified: modified_time(&file) })
}

/// Writes the editor's text, unless the file changed on disk since `opened`. Returns the file's new
/// modification time. The target is checked again, so a link put in place since opening is refused.
fn save_text(root: &Path, path: &str, text: &str, opened: Option<SystemTime>) -> Result<Option<SystemTime>, String> {
    let file = working_file(root, path)?;
    if modified_time(&file) != opened {
        return Err(tr("The file changed on disk since you opened it. Reload it, then reapply your edits.").into());
    }
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    Ok(modified_time(&file))
}

fn modified_time(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

impl ToolWindow for EditorWindow {
    fn id(&self) -> String {
        format!("editor:{}", self.path)
    }

    fn title(&self) -> String {
        let name = self.path.rsplit('/').next().unwrap_or(&self.path);
        if self.has_unsaved_changes() {
            tr_fmt!("{name} — edited", name = name)
        } else {
            name.to_string()
        }
    }

    fn default_size(&self) -> egui::Vec2 {
        egui::vec2(820.0, 620.0)
    }

    fn has_unsaved_changes(&self) -> bool {
        self.loaded && self.text != self.saved
    }

    fn wants_close(&self) -> bool {
        self.close
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Ctx) {
        let c = theme::of(ui);
        ui.horizontal(|ui| {
            // The window title already names the file, so the path only adds information when the
            // file sits in a subfolder.
            if self.path.contains('/') {
                ui.label(RichText::new(&self.path).monospace().color(c.muted));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dirty = self.has_unsaved_changes();
                let save_shortcut =
                    ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S)));
                if widgets::primary_button(ui, &format!("{}  {}", icon::FLOPPY_DISK, tr("Save")), dirty).clicked()
                    || (save_shortcut && dirty)
                {
                    match self.save() {
                        Ok(()) => {
                            cx.notice(tr_fmt!("Saved {path}.", path = self.path), false);
                            cx.refresh();
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                if ui
                    .add_enabled(dirty, egui::Button::new(tr("Revert")))
                    .on_hover_text(tr("Discard your edits and reload the file"))
                    .clicked()
                {
                    self.load();
                }
            });
        });
        if let Some(error) = &self.error {
            widgets::error(ui, error);
        }
        ui.separator();
        if !self.loaded {
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // The box has a margin around the text, and a muted gutter of line numbers that
            // uses the editor's font. Long lines wrap to the window, as in the Mac app, and only
            // the first row of each line is numbered.
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(egui::Stroke::new(1.0, c.border))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    const GUTTER_SPACING: f32 = 10.0;
                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                    let color = ui.visuals().text_color();
                    let digits = self.text.split('\n').count().to_string().len();
                    let digit_width = ui.ctx().fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
                    // The text has what is left beside the numbers, their divider, and the gaps around it.
                    let wrap_width =
                        (ui.available_width() - digits as f32 * digit_width - 2.0 * GUTTER_SPACING - 1.0).max(20.0 * digit_width);
                    // The gutter and the editor share one layout, so the numbers follow the wrapping.
                    let layout = |ui: &egui::Ui, text: &str| {
                        let job = egui::text::LayoutJob::simple(text.to_owned(), font.clone(), color, wrap_width);
                        ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
                    };
                    let galley = layout(ui, &self.text);
                    let numbers = gutter_numbers(galley.rows.iter().map(|row| row.ends_with_newline), digits);
                    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap_width: f32| layout(ui, text.as_str());
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = GUTTER_SPACING;
                        let gutter = RichText::new(numbers.join("\n")).monospace().color(c.muted);
                        ui.add(egui::Label::new(gutter).wrap_mode(egui::TextWrapMode::Extend));
                        ui.separator();
                        ui.add(
                            egui::TextEdit::multiline(&mut self.text)
                                .code_editor()
                                .frame(egui::Frame::NONE)
                                .desired_width(wrap_width)
                                .desired_rows(30)
                                .lock_focus(true)
                                .layouter(&mut layouter),
                        )
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("File contents")));
                    });
                });
        });
    }
}

/// The gutter's text for each row of laid-out text: a right-aligned line number on the first
/// row of each line, and nothing on the rows a long line wraps onto.
fn gutter_numbers(rows_end_lines: impl Iterator<Item = bool>, digits: usize) -> Vec<String> {
    let mut line = 0;
    let mut starts_line = true;
    rows_end_lines
        .map(|ends_line| {
            let number = if starts_line {
                line += 1;
                format!("{line:>digits$}")
            } else {
                String::new()
            };
            starts_line = ends_line;
            number
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{gutter_numbers, open_text, save_text, MAX_EDIT_BYTES};

    #[test]
    fn wrapped_rows_are_not_numbered() {
        // Line 1 wraps onto a second row; line 2 fits; line 3 is the empty last line.
        let rows = [false, true, true, false];
        assert_eq!(gutter_numbers(rows.into_iter(), 2), [" 1", "", " 2", " 3"]);
    }

    #[test]
    fn numbers_are_right_aligned_to_the_widest() {
        let rows = std::iter::repeat_n(true, 9).chain([false]);
        let numbers = gutter_numbers(rows, 2);
        assert_eq!(numbers.first().map(String::as_str), Some(" 1"));
        assert_eq!(numbers.last().map(String::as_str), Some("10"));
    }

    #[test]
    fn a_working_file_opens_and_saves() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/a.txt"), "one\n").unwrap();
        let opened = open_text(root.path(), "src/a.txt").unwrap();
        assert_eq!(opened.text, "one\n");
        save_text(root.path(), "src/a.txt", "two\n", opened.modified).unwrap();
        assert_eq!(std::fs::read_to_string(root.path().join("src/a.txt")).unwrap(), "two\n");
    }

    #[test]
    fn a_path_outside_the_repository_is_refused() {
        let root = tempfile::tempdir().unwrap();
        assert!(open_text(root.path(), "../outside.txt").is_err());
        assert!(save_text(root.path(), "../outside.txt", "x", None).is_err());
    }

    #[test]
    fn a_file_over_the_limit_is_not_opened() {
        let root = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(root.path().join("big.txt")).unwrap();
        file.set_len(MAX_EDIT_BYTES + 1).unwrap();
        let message = open_text(root.path(), "big.txt").err().unwrap();
        assert!(message.contains("over 10 MB"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_file_is_refused_for_open_and_save_and_nothing_outside_changes() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&target, root.path().join("link.txt")).unwrap();

        let open = open_text(root.path(), "link.txt").err().unwrap();
        assert!(open.contains("is a symbolic link, so NiceGit will not write through it."), "{open}");
        let save = save_text(root.path(), "link.txt", "changed\n", None).unwrap_err();
        assert!(save.contains("symbolic link"), "{save}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("x.txt"), "keep\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("dir")).unwrap();
        assert!(open_text(root.path(), "dir/x.txt").is_err());
        assert!(save_text(root.path(), "dir/x.txt", "changed\n", None).is_err());
        assert_eq!(std::fs::read_to_string(outside.path().join("x.txt")).unwrap(), "keep\n");
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;
    #[test]
    fn preview_changes_only_the_manifest_version_and_does_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Cargo.toml");
        let before = "[package]\r\nversion = \"1.0.0\"\r\n[dependencies]\r\nversion = \"0.1\"\r\n";
        std::fs::write(&path, before).unwrap();
        let draft = EditorWindow::release_draft(dir.path().into(), "Cargo.toml".into(), "v2.1.0", None).unwrap();
        assert_eq!(draft.text, before.replace("1.0.0", "2.1.0"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), before);
        assert!(draft.has_unsaved_changes());
    }
}
