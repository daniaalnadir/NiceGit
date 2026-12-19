#![allow(dead_code)]
//! Compares two commits, or a commit with the working files: the changed files on the left, and
//! the selected file's change on the right. Changed PNG images show both versions side by side.

use crate::i18n::{tr, tr_count, tr_fmt};
use std::path::Path;
use std::sync::OnceLock;

use egui::{Color32, ColorImage, RichText, Shape, TextureHandle, TextureOptions, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::compare::ComparedFile;
use nicegit_core::diff::{parse_diff, DiffRequest};
use nicegit_core::{short, GitClient, GitError, Snapshot};

use crate::diff_view::{self, DiffContent};
use crate::theme;
use crate::tools::image_diff::{self, Difference, ImageControls, ImageDiffMode};
use crate::tools::{query, widgets, Ctx, Task, ToolWindow};

/// Extensions shown as images, as in the Mac app. HEIC is decoded through macOS's own image
/// tool, so on Windows and Linux it shows its size only.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "ico", "icns", "heic"];

pub struct CompareWindow {
    from: String,
    /// The newer side, or `None` for the working files.
    to: Option<String>,
    files: Refreshing<(), Vec<ComparedFile>>,
    /// The selected file's detail, keyed by its path.
    detail: Refreshing<String, Detail>,
    /// The path the detail was last requested for.
    detail_path: Option<String>,
    /// The diff options that detail was loaded with: whitespace and context.
    detail_request: DiffRequest,
    /// The textures for the shown image pair, rebuilt when a new detail arrives.
    textures: Option<Textures>,
    /// The swipe divider and onion skin positions for the shown image.
    image_controls: ImageControls,
    selected: Option<String>,
    split: bool,
    stale: bool,
}

/// What the right-hand pane shows for a selected file.
enum Detail {
    Diff(DiffContent),
    Images(ImagePair),
}

/// Both versions of an image. A side is `None` when the file does not exist on that side.
/// The versions of an image before and after a change; a side is `None` where the file did
/// not exist.
pub(crate) struct ImagePair {
    pub before: Option<ImageSide>,
    pub after: Option<ImageSide>,
    /// The changed pixels, worked out the first time the difference view is shown.
    pub difference: OnceLock<Option<Difference>>,
}

pub(crate) struct ImageSide {
    pub bytes: usize,
    /// The decoded picture, or `None` when this build cannot decode the format.
    pub image: Option<ColorImage>,
    /// Why the picture was not decoded, when it was refused for its size rather than its format.
    pub refusal: Option<&'static str>,
}

/// Images larger than this are not read, so a huge file cannot exhaust memory.
const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;

/// The largest width or height an image may have before it is decoded.
const MAX_IMAGE_DIMENSION: u32 = 16_384;

/// An image pair uploaded for drawing.
pub(crate) struct Textures {
    pub before: Option<TextureHandle>,
    pub after: Option<TextureHandle>,
    /// The difference picture, uploaded the first time it is shown.
    pub difference: Option<TextureHandle>,
}

impl ImagePair {
    /// Reads and decodes both versions of an image.
    pub fn read(before: Option<Vec<u8>>, after: Option<Vec<u8>>) -> Self {
        Self::from_sides(before.map(decode_side), after.map(decode_side))
    }

    fn from_sides(before: Option<ImageSide>, after: Option<ImageSide>) -> Self {
        Self { before, after, difference: OnceLock::new() }
    }

    /// Uploads both versions for drawing, named after `key`.
    pub fn textures(&self, ctx: &egui::Context, key: &str) -> Textures {
        let load = |side: &Option<ImageSide>, name: &str| {
            side.as_ref()
                .and_then(|side| side.image.as_ref())
                .map(|image| ctx.load_texture(format!("{key}-{name}"), image.clone(), TextureOptions::LINEAR))
        };
        Textures { before: load(&self.before, "before"), after: load(&self.after, "after"), difference: None }
    }

    /// Draws the pair in the chosen comparison mode, with the mode control above it. Returns the
    /// mode the person picked this frame, if they picked one.
    pub fn show(
        &self,
        ui: &mut Ui,
        textures: Option<&mut Textures>,
        controls: &mut ImageControls,
        mode: ImageDiffMode,
    ) -> Option<ImageDiffMode> {
        let current = image_diff::effective_mode(self, mode);
        let chosen = image_diff::mode_control(ui, self, current);
        match image_diff::effective_mode(self, chosen.unwrap_or(current)) {
            ImageDiffMode::SideBySide => self.show_side_by_side(ui, textures.as_deref()),
            other => image_diff::show_overlay(self, ui, textures, controls, other),
        }
        chosen
    }

    /// Draws the two versions side by side, each with its dimensions and file size.
    fn show_side_by_side(&self, ui: &mut Ui, textures: Option<&Textures>) {
        let muted = theme::of(ui).muted;
        ui.columns(2, |columns| {
            image_pane(
                &mut columns[0],
                tr("Before"),
                self.before.as_ref(),
                textures.and_then(|t| t.before.as_ref()),
                tr("Added in this change"),
                muted,
            );
            image_pane(
                &mut columns[1],
                tr("After"),
                self.after.as_ref(),
                textures.and_then(|t| t.after.as_ref()),
                tr("Deleted in this change"),
                muted,
            );
        });
    }
}

impl CompareWindow {
    /// Compares `from` (the older side) with `to`, or with the working files when `to` is `None`.
    pub fn new(from: String, to: Option<String>) -> Self {
        Self {
            from,
            to,
            files: Refreshing::new(),
            detail: Refreshing::new(),
            detail_path: None,
            detail_request: DiffRequest::default(),
            textures: None,
            image_controls: ImageControls::default(),
            selected: None,
            split: false,
            stale: true,
        }
    }

    fn label_for(snapshot: &Snapshot, hash: &str) -> String {
        match snapshot.commits.iter().find(|commit| commit.hash == hash) {
            Some(commit) => format!("{} {}", commit.short_hash, commit.subject),
            None => short(hash).to_string(),
        }
    }
}

impl ToolWindow for CompareWindow {
    fn id(&self) -> String {
        format!("compare:{}:{}", self.from, self.to.as_deref().unwrap_or("working"))
    }

    fn title(&self) -> String {
        tr("Compare").to_string()
    }

    fn default_size(&self) -> egui::Vec2 {
        egui::vec2(980.0, 600.0)
    }

    fn repository_changed(&mut self, _snapshot: &Snapshot) {
        // Working-file comparisons change with every edit, so reread both lists and details.
        self.stale = true;
        self.detail_path = None;
    }

    fn ui(&mut self, ui: &mut Ui, cx: &mut Ctx) {
        let ctx = ui.ctx().clone();
        if self.stale {
            self.stale = false;
            let from = self.from.clone();
            let to = self.to.clone();
            let task = query(&ctx, cx.repo, move |client, directory| client.compare_files(&from, to.as_deref(), directory));
            self.files.start((), task);
        }
        self.files.settle();
        if let Some(Ok(files)) = self.files.value(&()) {
            if self.selected.is_none() {
                self.selected = files.first().map(|file| file.path.clone());
            }
        }

        // Request the selected file's detail whenever the selection differs from what was asked.
        // A change to the whitespace or context setting asks again too.
        let request = cx.diff_request();
        if self.detail_path != self.selected || self.detail_request != request {
            if let Some(path) = self.selected.clone() {
                let from = self.from.clone();
                let to = self.to.clone();
                let request_path = path.clone();
                self.detail_request = request;
                let task = query(&ctx, cx.repo, move |client, directory| {
                    load_detail(client, directory, &from, to.as_deref(), &request_path, request)
                });
                self.detail.start(path.clone(), task);
                self.detail_path = Some(path);
                self.textures = None;
            }
        }
        if self.detail.settle() {
            self.textures = None;
        }
        let image_mode = cx.image_diff_mode;

        self.header(ui, cx.snapshot);
        ui.separator();
        match self.files.value(&()) {
            None => widgets::loading(ui, tr("Comparing files")),
            Some(Err(error)) => widgets::error(ui, &message(error)),
            Some(Ok(files)) if files.is_empty() => {
                widgets::empty_state(ui, icon::CHECK_CIRCLE, tr("No differences in tracked files"));
            }
            Some(Ok(_)) => {
                let mut clicked: Option<String> = None;
                egui::Panel::left(ui.scope_id().with("compare_files")).resizable(true).default_size(280.0).size_range(180.0..=460.0).show(
                    ui,
                    |ui| {
                        if let Some(Ok(files)) = self.files.value(&()) {
                            clicked = file_list(ui, files, self.selected.as_deref());
                        }
                    },
                );
                if let Some(path) = clicked {
                    self.selected = Some(path);
                }
                let mut image_mode_picked = None;
                egui::CentralPanel::default().show(ui, |ui| image_mode_picked = self.detail_pane(ui, &ctx, image_mode));
                if let Some(mode) = image_mode_picked {
                    cx.set_image_diff_mode(mode);
                }
            }
        }
    }
}

impl CompareWindow {
    fn header(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        let c = theme::of(ui);
        let to_label = match &self.to {
            Some(to) => Self::label_for(snapshot, to),
            None => tr("working files").to_string(),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::SCALES).size(16.0).color(c.muted));
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} {} {}",
                        Self::label_for(snapshot, &self.from),
                        egui_phosphor::regular::ARROW_RIGHT,
                        to_label
                    ))
                    .strong(),
                );
                let count = match self.files.value(&()) {
                    Some(Ok(files)) => tr_count("{count} changed file", "{count} changed files", files.len()),
                    Some(Err(_)) => tr("Comparison unavailable").to_string(),
                    None => tr("Comparing…").to_string(),
                };
                ui.label(RichText::new(count).small().color(c.muted));
            });
        });
    }

    /// Draws the selected file's change. Returns the image mode the person picked, if any.
    fn detail_pane(&mut self, ui: &mut Ui, ctx: &egui::Context, image_mode: ImageDiffMode) -> Option<ImageDiffMode> {
        let Some(path) = self.selected.clone() else {
            widgets::empty_state(ui, icon::GIT_DIFF, tr("Select a file to see how it changed"));
            return None;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(&path).strong()).on_hover_text(&path);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Only text diffs can be shown side by side; images always use the two panes.
                if !is_image(&path) {
                    crate::tools::widgets::checkbox(ui, true, &mut self.split, tr("Side by side"));
                }
            });
        });
        ui.separator();
        if self.textures.is_none() {
            if let Some(Ok(Detail::Images(pair))) = self.detail.value(&path) {
                self.textures = Some(pair.textures(ctx, &path));
            }
        }
        let mut picked = None;
        match self.detail.value(&path) {
            None => widgets::loading(ui, tr("Loading the change")),
            Some(Err(error)) => widgets::error(ui, &message(error)),
            Some(Ok(Detail::Diff(content))) => diff_view::show(ui, content, self.split),
            Some(Ok(Detail::Images(pair))) => picked = pair.show(ui, self.textures.as_mut(), &mut self.image_controls, image_mode),
        }
        picked
    }
}

/// The changed files, with a coloured change letter. Returns the file clicked this frame.
fn file_list(ui: &mut Ui, files: &[ComparedFile], selected: Option<&str>) -> Option<String> {
    let mut clicked = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for file in files {
            let is_selected = selected == Some(file.path.as_str());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&file.status).monospace().strong().color(widgets::change_letter_color(ui, &file.status)));
                let response = ui.selectable_label(is_selected, file.path.as_str()).on_hover_text(&file.path);
                if response.clicked() {
                    clicked = Some(file.path.clone());
                }
            });
        }
    });
    clicked
}

/// One version of an image with its dimensions and file size.
fn image_pane(ui: &mut Ui, title: &str, side: Option<&ImageSide>, texture: Option<&TextureHandle>, missing: &str, muted: Color32) {
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong());
            if let Some(side) = side {
                let dimensions = side
                    .image
                    .as_ref()
                    .map(|image| format!("{} × {} · ", image.resolution()[0], image.resolution()[1]))
                    .unwrap_or_default();
                ui.label(RichText::new(format!("{dimensions}{}", human_size(side.bytes))).monospace().small().color(muted));
            }
        });
        ui.add_space(6.0);
        match (side, texture) {
            (None, _) => {
                ui.add_space(24.0);
                ui.label(RichText::new(missing).color(muted));
            }
            (Some(side), Some(texture)) if side.image.is_some() => {
                let available = ui.available_size();
                let image = egui::Image::from_texture(texture).max_size(egui::vec2(available.x.max(40.0), (available.y - 8.0).max(40.0)));
                // The checkerboard is painted behind the image once its place is known.
                let behind = ui.painter().add(Shape::Noop);
                let response = ui.add(image).on_hover_text(tr_fmt!("{title} image", title = title));
                ui.painter().set(behind, image_diff::checkerboard_shape(response.rect, ui.visuals().dark_mode));
            }
            (Some(side), _) => {
                ui.add_space(24.0);
                ui.label(RichText::new(side.refusal.unwrap_or_else(|| tr("This format cannot be previewed"))).color(muted));
            }
        }
    });
}

/// Whether a path is an image by its extension.
pub(crate) fn is_image(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
}

/// The change to one file: either its text diff, or both images for an image file.
fn load_detail(
    client: &GitClient,
    directory: &Path,
    from: &str,
    to: Option<&str>,
    path: &str,
    request: DiffRequest,
) -> nicegit_core::Result<Detail> {
    if is_image(path) {
        let before = read_image_side(client, directory, Some(from), path)?;
        let after = read_image_side(client, directory, to, path)?;
        return Ok(Detail::Images(ImagePair::from_sides(before, after)));
    }
    let patch = client.compare_file_diff(from, to, path, request, directory)?;
    Ok(Detail::Diff(DiffContent::new(path.to_string(), parse_diff(&patch))))
}

/// Reads one version of an image. A file over `MAX_IMAGE_BYTES` is refused before its bytes are read.
/// `None` means the file does not exist on that side.
fn read_image_side(client: &GitClient, directory: &Path, revision: Option<&str>, path: &str) -> nicegit_core::Result<Option<ImageSide>> {
    let Some(size) = image_size(client, directory, revision, path)? else {
        return Ok(None);
    };
    if size > MAX_IMAGE_BYTES {
        return Ok(Some(ImageSide {
            bytes: usize::try_from(size).unwrap_or(usize::MAX),
            image: None,
            refusal: Some(tr("This image is too large to preview (over 50 MB).")),
        }));
    }
    Ok(client.file_bytes_at(revision, path, directory)?.map(decode_side))
}

/// The size of one version of a file, without reading it. `None` when the file is not there.
fn image_size(client: &GitClient, directory: &Path, revision: Option<&str>, path: &str) -> nicegit_core::Result<Option<u64>> {
    let relative = Path::new(path);
    if path.is_empty() || !relative.components().all(|component| matches!(component, std::path::Component::Normal(_))) {
        return Err(GitError::failed("read file", "This path is not inside the repository."));
    }
    match revision {
        None => Ok(std::fs::metadata(directory.join(relative)).ok().filter(|metadata| metadata.is_file()).map(|metadata| metadata.len())),
        Some(revision) => {
            // `cat-file -s` gives the stored size of the blob. A path that is not there fails, which means no file.
            let object = format!("{revision}:{path}");
            Ok(client.run(&["cat-file", "-s", &object], directory).ok().and_then(|text| text.trim().parse::<u64>().ok()))
        }
    }
}

/// Decodes one version of an image. Formats this build cannot decode keep their size only.
fn decode_side(bytes: Vec<u8>) -> ImageSide {
    let size = bytes.len();
    if let Some(refusal) = dimensions_refusal(&bytes) {
        return ImageSide { bytes: size, image: None, refusal: Some(refusal) };
    }
    let decoded = image::load_from_memory(&bytes).ok().or_else(|| largest_icns_png(&bytes)).or_else(|| decode_with_sips(&bytes));
    let image = decoded.map(|decoded| {
        let rgba = decoded.to_rgba8();
        let dimensions = [rgba.width() as usize, rgba.height() as usize];
        ColorImage::from_rgba_unmultiplied(dimensions, rgba.as_raw())
    });
    ImageSide { bytes: size, image, refusal: None }
}

/// The message for a picture whose header says it is larger than `MAX_IMAGE_DIMENSION` on a side.
/// Only the header is read, so nothing is decoded. A format whose header cannot be read gives no refusal.
fn dimensions_refusal(bytes: &[u8]) -> Option<&'static str> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    (width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION)
        .then(|| tr("This image is too large to preview (over 16384 × 16384 pixels)."))
}

/// Decodes formats such as HEIC with `sips`, which every Mac has, by converting to PNG.
#[cfg(target_os = "macos")]
fn decode_with_sips(bytes: &[u8]) -> Option<image::DynamicImage> {
    let folder = tempfile_folder()?;
    let (input, output) = (folder.join("image"), folder.join("image.png"));
    let decoded = std::fs::write(&input, bytes).ok().and_then(|_| {
        let converted = std::process::Command::new("/usr/bin/sips")
            .args(["-s", "format", "png"])
            .arg(&input)
            .arg("--out")
            .arg(&output)
            .output()
            .ok()?;
        if !converted.status.success() {
            return None;
        }
        // The converted PNG is checked by its header before it is decoded, as the input is.
        let (width, height) = image::ImageReader::open(&output).ok()?.with_guessed_format().ok()?.into_dimensions().ok()?;
        if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
            return None;
        }
        image::open(&output).ok()
    });
    let _ = std::fs::remove_dir_all(&folder);
    decoded
}

#[cfg(not(target_os = "macos"))]
fn decode_with_sips(_bytes: &[u8]) -> Option<image::DynamicImage> {
    None
}

/// A new private folder for one conversion.
#[cfg(target_os = "macos")]
fn tempfile_folder() -> Option<std::path::PathBuf> {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let folder = std::env::temp_dir().join(format!("nicegit-image-{}-{unique}", std::process::id()));
    std::fs::create_dir(&folder).ok()?;
    Some(folder)
}

/// The largest PNG image inside an Apple icon file. Each entry is a four-byte type and a
/// four-byte big-endian length that includes this header; modern icon sizes store PNG data.
fn largest_icns_png(bytes: &[u8]) -> Option<image::DynamicImage> {
    if bytes.get(..4) != Some(b"icns") {
        return None;
    }
    let mut offset = 8;
    let mut best: Option<image::DynamicImage> = None;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let length = u32::from_be_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if length < 8 {
            break;
        }
        let data = bytes.get(offset + 8..offset + length)?;
        if data.starts_with(b"\x89PNG") {
            if let Ok(image) = image::load_from_memory_with_format(data, image::ImageFormat::Png) {
                if best.as_ref().is_none_or(|current| image.width() > current.width()) {
                    best = Some(image);
                }
            }
        }
        offset += length;
    }
    best
}

/// A byte count as a short human-readable size, such as "12.4 KB".
pub(crate) fn human_size(bytes: usize) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return tr_fmt!("{bytes} bytes", bytes = bytes);
    }
    // After the first division the value is in kilobytes, the first unit.
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn message(error: &GitError) -> String {
    match error {
        GitError::CommandFailed { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// The latest answer to a background query. A refresh keeps the previous answer on screen until
/// the new one arrives, so the window does not flicker while it reloads.
struct Refreshing<K, T> {
    shown: Option<(K, Task<nicegit_core::Result<T>>)>,
    pending: Option<(K, Task<nicegit_core::Result<T>>)>,
}

impl<K: PartialEq, T: Send + 'static> Refreshing<K, T> {
    fn new() -> Self {
        Self { shown: None, pending: None }
    }

    /// Replaces any request still in flight; only the newest answer is kept.
    fn start(&mut self, key: K, task: Task<nicegit_core::Result<T>>) {
        self.pending = Some((key, task));
    }

    /// Moves a finished request into place. Returns true when a new answer arrived.
    fn settle(&mut self) -> bool {
        let finished = self.pending.as_mut().is_some_and(|(_, task)| !task.is_pending());
        if finished {
            self.shown = self.pending.take();
        }
        finished
    }

    /// The answer for `key`, once it has arrived.
    fn value(&mut self, key: &K) -> Option<&nicegit_core::Result<T>> {
        match &mut self.shown {
            Some((shown, task)) if shown == key => task.get(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255])).write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn dimensions(side: &ImageSide) -> Option<[usize; 2]> {
        side.image.as_ref().map(|image| image.resolution())
    }

    #[test]
    fn tiff_and_ico_images_are_decoded() {
        assert_eq!(dimensions(&decode_side(encoded(5, 4, image::ImageFormat::Tiff))), Some([5, 4]));
        assert_eq!(dimensions(&decode_side(encoded(16, 16, image::ImageFormat::Ico))), Some([16, 16]));
    }

    #[test]
    fn apple_icons_show_their_largest_png() {
        let mut entries = Vec::new();
        for (kind, size) in [(b"ic07", 128), (b"ic08", 256), (b"icp4", 16)] {
            let png = encoded(size, size, image::ImageFormat::Png);
            entries.extend_from_slice(kind);
            entries.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
            entries.extend_from_slice(&png);
        }
        let mut file = b"icns".to_vec();
        file.extend_from_slice(&(entries.len() as u32 + 8).to_be_bytes());
        file.extend_from_slice(&entries);
        assert_eq!(dimensions(&decode_side(file)), Some([256, 256]));
        assert!(decode_side(b"icns\0\0\0\x08".to_vec()).image.is_none(), "an empty icon file has no image");
    }

    #[test]
    fn heic_is_listed_as_an_image_and_unreadable_bytes_have_no_preview() {
        assert!(is_image("photos/IMG_0001.HEIC"));
        assert!(decode_side(b"not really heic".to_vec()).image.is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn heic_images_are_decoded_on_macos() {
        let folder = crate::ui_tests::temp_dir();
        let (png, heic) = (folder.path().join("in.png"), folder.path().join("out.heic"));
        std::fs::write(&png, encoded(6, 5, image::ImageFormat::Png)).unwrap();
        let made =
            std::process::Command::new("/usr/bin/sips").args(["-s", "format", "heic"]).arg(&png).arg("--out").arg(&heic).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let side = decode_side(std::fs::read(&heic).unwrap());
        assert_eq!(dimensions(&side), Some([6, 5]));
    }

    #[test]
    fn an_image_wider_than_the_limit_is_refused_from_its_header_alone() {
        let too_wide = encoded(MAX_IMAGE_DIMENSION + 1, 1, image::ImageFormat::Png);
        let side = decode_side(too_wide);
        assert!(side.image.is_none(), "an oversized image is not decoded");
        assert!(side.refusal.is_some_and(|text| text.contains("16384")));
        let at_limit = decode_side(encoded(MAX_IMAGE_DIMENSION, 1, image::ImageFormat::Png));
        assert!(at_limit.refusal.is_none());
        assert_eq!(dimensions(&at_limit), Some([MAX_IMAGE_DIMENSION as usize, 1]));
    }

    #[test]
    fn an_image_over_fifty_megabytes_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(folder.path().join("huge.png")).unwrap();
        file.set_len(MAX_IMAGE_BYTES + 1).unwrap();
        let client = GitClient::new();
        let side = read_image_side(&client, folder.path(), None, "huge.png").unwrap().expect("the file exists");
        assert!(side.image.is_none());
        assert!(side.refusal.is_some_and(|text| text.contains("50 MB")));
        assert_eq!(side.bytes as u64, MAX_IMAGE_BYTES + 1);
    }

    #[test]
    fn a_missing_image_side_is_none_and_a_path_outside_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let client = GitClient::new();
        assert!(read_image_side(&client, folder.path(), None, "absent.png").unwrap().is_none());
        assert!(read_image_side(&client, folder.path(), None, "../escape.png").is_err());
    }
}
