//! The diff view: unified or side by side, with word highlights, a find bar, and line selection
//! for staging individual lines. Rows are virtualised, so large diffs stay responsive. Long
//! lines wrap, within each side of a split diff as in the Mac app, and across the unified view,
//! so no line is cut off at the panel edge.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Key, Rect, RichText, ScrollArea, Sense, Stroke, TextStyle, Ui};
use egui_phosphor::regular as icon;
use nicegit_core::diff::{side_by_side, DiffLine, DiffLineKind, SplitRow};
use nicegit_core::inline::{self, InlineChange};
use nicegit_core::word_diff::{self, WordKind, WordRow, WordSegment};

use crate::i18n::{tr, tr_fmt};
use crate::syntax;
use crate::theme;
use crate::tools::widgets;

/// Digits reserved for each line number.
const NUMBER_COLUMNS: f32 = 5.0;
/// Space between the two sides of a split diff.
const SPLIT_GAP: f32 = 2.0;
/// Space around line numbers and text.
const PADDING: f32 = 6.0;
/// Width of the bar that marks a selected line.
const SELECTION_BAR: f32 = 3.0;
/// Room kept free for the vertical scroll bar, so the horizontal extent does not overflow.
const SCROLLBAR_ALLOWANCE: f32 = 14.0;
/// Columns a tab is drawn as.
const TAB_COLUMNS: usize = 4;
/// The fewest columns of text a side of a split diff keeps before the view scrolls instead.
const MIN_WRAP_COLUMNS: usize = 20;

/// Rows per line, with the bits of the font size, wrap width and character width they were
/// measured for.
type WrappedRows = ((u32, u32, u32), std::sync::Arc<Vec<Measured>>);

/// One line laid out at a width: how many rows it wraps onto, and how tall its text is. The
/// height is measured rather than multiplied out, because egui rounds each row to whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measured {
    rows: usize,
    height: f32,
}

/// A diff prepared for display: its lines, their side-by-side arrangement, and the parts of
/// paired lines that changed.
pub struct DiffContent {
    pub title: String,
    pub lines: Vec<DiffLine>,
    pub split: Vec<SplitRow>,
    /// Changed words within each paired deletion and addition, keyed by line index.
    highlights: std::collections::BTreeMap<usize, InlineChange>,
    /// The row each line is drawn in, when shown side by side.
    split_row_of_line: Vec<usize>,
    /// The widest line, in columns.
    max_columns: usize,
    /// Each line's width in columns.
    line_columns: Vec<usize>,
    /// How many rows each line wraps onto, measured with the layout the view draws with, and
    /// the font size and width they were measured for.
    wrapped_rows: std::sync::Mutex<Option<WrappedRows>>,
    /// Each run of added and removed lines, as indices into `lines`, worked out when first needed.
    blocks: std::sync::OnceLock<Vec<BTreeSet<usize>>>,
    /// Which hunks show syntax colours, and in what language.
    syntax: syntax::Plan,
    /// The diff as word rows, worked out when first needed. Boxed, since only the Words layout
    /// uses it and it would otherwise add to every diff's size.
    words: std::sync::OnceLock<Box<WordPlan>>,
    /// How each line's Git file header is shown: most are hidden, and a diff of several files
    /// keeps one banner naming each file.
    headers: Vec<Header>,
}

/// How a line is shown with respect to Git's file headers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Header {
    /// Not a file header, or one worth reading (a mode change, rename, or binary note).
    Shown,
    /// `diff --git`, `index`, `---` or `+++`: Git's bookkeeping, which repeats the path the panel
    /// already shows, so it takes no room.
    Hidden,
    /// The `diff --git` line of a diff covering several files, drawn as a banner with the path.
    File(String),
}

/// Works out which lines are Git's file headers and how each is shown. Only metadata before a
/// file's first hunk is considered, since file content can resemble these headers.
fn file_headers(lines: &[DiffLine]) -> Vec<Header> {
    let starts_file = |line: &DiffLine| {
        line.kind == DiffLineKind::Metadata && ["diff --git ", "diff --cc ", "diff --combined "].iter().any(|p| line.text.starts_with(p))
    };
    let several = lines.iter().filter(|line| starts_file(line)).count() > 1;
    let mut headers = vec![Header::Shown; lines.len()];
    let mut in_header = false;
    let mut banner: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        if starts_file(line) {
            in_header = true;
            headers[index] = if several {
                banner = Some(index);
                Header::File(path_of_diff_line(&line.text))
            } else {
                Header::Hidden
            };
            continue;
        }
        if line.kind != DiffLineKind::Metadata {
            in_header = false;
            continue;
        }
        if !in_header {
            continue;
        }
        if line.text.starts_with("index ") {
            headers[index] = Header::Hidden;
        } else if let Some(path) = line.text.strip_prefix("+++ ").or_else(|| line.text.strip_prefix("--- ")) {
            headers[index] = Header::Hidden;
            // The new path names the file best; a deleted file has only the old one.
            let path = path.strip_prefix("b/").or_else(|| path.strip_prefix("a/"));
            if let (Some(path), Some(banner)) = (path, banner) {
                if line.text.starts_with("+++ ") || !matches!(&headers[banner], Header::File(p) if !p.is_empty()) {
                    headers[banner] = Header::File(path.to_string());
                }
            }
        }
    }
    headers
}

/// A readable path from a `diff --git a/x b/x` line, used until a `+++` line gives a better one.
fn path_of_diff_line(text: &str) -> String {
    let rest = text.split_once(' ').and_then(|(_, rest)| rest.split_once(' ')).map_or(text, |(_, rest)| rest);
    let half = rest.len() / 2;
    // With equal paths the line reads "a/x b/x": the second half, after the space, is "b/x".
    match rest.get(half + 1..).and_then(|second| second.strip_prefix("b/")) {
        Some(path) if rest.get(..half).and_then(|first| first.strip_prefix("a/")) == Some(path) => path.to_string(),
        _ => rest.to_string(),
    }
}

/// A word diff prepared for display: its rows, the row each line is drawn in, and how tall
/// each row is at the width it was last drawn with.
struct WordPlan {
    rows: Vec<WordRow>,
    row_of_line: Vec<usize>,
    heights: std::sync::Mutex<Option<WrappedRows>>,
}

impl DiffContent {
    pub fn new(title: String, lines: Vec<DiffLine>) -> Self {
        let split = side_by_side(&lines);
        let mut split_row_of_line = vec![0; lines.len()];
        for (row, split_row) in split.iter().enumerate() {
            match *split_row {
                SplitRow::Banner(index) => split_row_of_line[index] = row,
                SplitRow::Pair { left, right } => {
                    for index in [left, right].into_iter().flatten() {
                        split_row_of_line[index] = row;
                    }
                }
            }
        }
        let line_columns: Vec<usize> = lines.iter().map(|line| columns(&line.text)).collect();
        let max_columns = line_columns.iter().copied().max().unwrap_or(0);
        let highlights = inline::highlights(&lines);
        let syntax = syntax::Plan::new(&lines);
        let headers = file_headers(&lines);
        Self {
            title,
            lines,
            split,
            highlights,
            split_row_of_line,
            max_columns,
            line_columns,
            wrapped_rows: Default::default(),
            blocks: Default::default(),
            syntax,
            words: Default::default(),
            headers,
        }
    }

    /// Whether a line is one of Git's file headers that takes no room.
    fn is_hidden(&self, line: usize) -> bool {
        self.headers.get(line) == Some(&Header::Hidden)
    }

    /// The path a file banner names, when the line is one.
    fn file_banner(&self, line: usize) -> Option<&str> {
        match self.headers.get(line) {
            Some(Header::File(path)) => Some(path),
            _ => None,
        }
    }

    /// Whether a row of the current layout is only hidden headers.
    fn row_hidden(&self, row: usize, words: bool, split: bool) -> bool {
        if words {
            matches!(self.word_plan().rows[row], WordRow::Context(line) | WordRow::Other(line) if self.is_hidden(line))
        } else if split {
            matches!(self.split[row], SplitRow::Banner(line) if self.is_hidden(line))
        } else {
            self.is_hidden(row)
        }
    }

    /// The diff as word rows, with the row each line is drawn in.
    fn word_plan(&self) -> &WordPlan {
        self.words.get_or_init(|| {
            let rows = word_diff::word_rows(&self.lines);
            let mut row_of_line = vec![0; self.lines.len()];
            for (row, word_row) in rows.iter().enumerate() {
                match word_row {
                    WordRow::Context(line) | WordRow::Other(line) => row_of_line[*line] = row,
                    WordRow::Merged { source_lines, .. } => {
                        for &line in source_lines {
                            row_of_line[line] = row;
                        }
                    }
                }
            }
            Box::new(WordPlan { rows, row_of_line, heights: Default::default() })
        })
    }

    /// How many rows each word row takes when wrapped at `width`. A plain line is measured as
    /// it is in the unified view; a merged row is laid out with its changed words.
    fn word_heights(&self, ctx: &egui::Context, font: &FontId, width: f32, char_width: f32) -> std::sync::Arc<Vec<Measured>> {
        let key = (font.size.to_bits(), width.to_bits(), char_width.to_bits());
        let mut cache = self.word_plan().heights.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((measured, heights)) = cache.as_ref() {
            if *measured == key {
                return heights.clone();
            }
        }
        // Measured before the fonts are borrowed, since measuring a line takes them too.
        let lines = self.rows_at(ctx, font, width, char_width);
        let colors = theme::colors(false);
        let heights: Vec<Measured> = ctx.fonts_mut(|fonts| {
            self.word_plan()
                .rows
                .iter()
                .map(|row| match row {
                    WordRow::Context(line) | WordRow::Other(line) => lines[*line],
                    WordRow::Merged { segments, .. } => {
                        let mut job = merged_job(segments, font, &colors, Color32::WHITE);
                        wrap_line(&mut job, DiffLineKind::Context, width, char_width);
                        let galley = fonts.layout_job(job);
                        Measured { rows: galley.rows.len().max(1), height: galley.size().y }
                    }
                })
                .collect()
        });
        let heights = std::sync::Arc::new(heights);
        *cache = Some((key, heights.clone()));
        heights
    }

    /// How many rows each line takes when wrapped at `width` for code. Lines wrap between words
    /// where they can, so this is measured from the laid-out text, once for each width.
    fn rows_at(&self, ctx: &egui::Context, font: &FontId, width: f32, char_width: f32) -> std::sync::Arc<Vec<Measured>> {
        let key = (font.size.to_bits(), width.to_bits(), char_width.to_bits());
        let mut cache = self.wrapped_rows.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((measured, rows)) = cache.as_ref() {
            if *measured == key {
                return rows.clone();
            }
        }
        let rows: Vec<Measured> = ctx.fonts_mut(|fonts| {
            self.lines
                .iter()
                .map(|line| {
                    let mut job = layout(&line.text, font, Color32::WHITE, &[], &[]);
                    wrap_line(&mut job, line.kind, width, char_width);
                    let galley = fonts.layout_job(job);
                    Measured { rows: galley.rows.len().max(1), height: galley.size().y }
                })
                .collect()
        });
        let rows = std::sync::Arc::new(rows);
        *cache = Some((key, rows.clone()));
        rows
    }

    /// Whether only one side has lines, as for a new or deleted file; such a diff is always
    /// shown in one column, since the other would be blank.
    pub fn is_one_sided(&self) -> bool {
        // A changed file keeps unchanged lines on both sides; only an added or removed file has
        // none, and lines of one kind.
        let has = |kind: DiffLineKind| self.lines.iter().any(|line| line.kind == kind);
        !has(DiffLineKind::Context) && (!has(DiffLineKind::Deletion) || !has(DiffLineKind::Addition))
    }

    /// Each run of added and removed lines, joined across Git's missing-newline note.
    fn blocks(&self) -> &[BTreeSet<usize>] {
        self.blocks
            .get_or_init(|| nicegit_core::staging::DiffHunk::grouped(&self.lines, 0).into_iter().map(|hunk| hunk.changed_indices).collect())
    }

    pub fn is_empty(&self) -> bool {
        !self.lines.iter().any(|line| matches!(line.kind, DiffLineKind::Addition | DiffLineKind::Deletion | DiffLineKind::Context))
    }

    /// How many hunks of the diff are coloured by language, for tests.
    #[cfg(test)]
    pub fn coloured_hunks(&self) -> usize {
        self.syntax.coloured_hunks()
    }

    fn row_of(&self, line: usize, split: bool) -> usize {
        if split {
            self.split_row_of_line.get(line).copied().unwrap_or(0)
        } else {
            line
        }
    }
}

fn columns(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { TAB_COLUMNS } else { 1 }).sum()
}

/// Whether a line is a header, drawn from the column where code content starts rather than from
/// the marker column, so it lines up with the code beside it.
fn is_header(kind: DiffLineKind) -> bool {
    matches!(kind, DiffLineKind::Metadata | DiffLineKind::Hunk)
}

/// How far right of the text edge a line's text starts. Code lines begin with a one-character
/// marker (' ', '+' or '-'); headers skip that marker so they start where code content starts.
fn text_offset(kind: DiffLineKind, char_width: f32) -> f32 {
    if is_header(kind) {
        char_width
    } else {
        0.0
    }
}

/// The width a line's text wraps at, given the width for code. A header starts one character
/// further right, so it has one character less room.
fn wrap_width_of(kind: DiffLineKind, width: f32, char_width: f32) -> f32 {
    (width - text_offset(kind, char_width)).max(char_width)
}

/// Sets how a line wraps at `width` for code. File headers (`diff --git`, `index`, `---`, `+++`)
/// stay on one line and end in an ellipsis when too long, since the file's path is already in
/// the panel's title; code and hunk headers wrap between words.
fn wrap_line(job: &mut LayoutJob, kind: DiffLineKind, width: f32, char_width: f32) {
    job.wrap.max_width = wrap_width_of(kind, width, char_width);
    if kind == DiffLineKind::Metadata {
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
    }
}

/// Shortens a header to `columns` characters by replacing part of its middle with an ellipsis,
/// cutting only at path or word boundaries so the end, with the file's name, stays whole.
/// Returns `None` when the header fits, or when no boundary allows a cut; the caller then lets
/// the line end in an ellipsis instead.
fn elide_header(text: &str, columns: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= columns || !text.contains('/') {
        return None;
    }
    // Keep at least the first word ("diff", "index", "---"), so the line's kind stays readable.
    let first_word = chars.iter().position(|&c| c == ' ').map_or(chars.len(), |space| space + 1);
    // The tail is the last path, from the space before it where that fits, otherwise from the
    // first '/' in it that leaves room for the head.
    let last_path = chars.iter().rposition(|&c| c == ' ').unwrap_or(0).max(1);
    let tail = (last_path..chars.len())
        .filter(|&i| chars[i - 1] == '/' || chars[i] == ' ')
        .find(|&i| chars.len() - i + 1 + first_word <= columns)?;
    // The head ends after a '/' or a space, and is the longest that fits before the ellipsis.
    let room = columns - (chars.len() - tail) - 1;
    let head = (first_word..=room.min(tail)).rev().find(|&i| matches!(chars[i - 1], '/' | ' '))?;
    let mut elided: String = chars[..head].iter().collect();
    elided.push('…');
    elided.extend(&chars[tail..]);
    Some(elided)
}

/// The find bar's state. The caller keeps it between frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffFind {
    pub query: String,
    /// Which match is current, counted from the first match in the diff.
    pub current: usize,
}

/// How the diff is shown, and what the user has selected. The caller keeps it between frames.
#[derive(Clone, Debug, Default)]
pub struct DiffOptions {
    pub split: bool,
    /// Whether changed words are merged into one line each. It takes the place of `split`, and
    /// lines cannot be selected or staged in this layout.
    pub words: bool,
    pub find: DiffFind,
    /// Whether added and removed lines can be selected, for staging individual lines.
    pub selectable: bool,
    /// Selected added and removed lines, as indices into `DiffContent::lines`. Clicking a line
    /// toggles it. Dragging sets every line the pointer crosses to the state of the line where
    /// the drag began.
    pub selected: BTreeSet<usize>,
    /// The buttons a run of changed lines shows while the pointer is over it, when the lines
    /// are selectable.
    pub block_buttons: Option<BlockButtons>,
}

/// The buttons shown on a hovered run of changed lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockButtons {
    /// Unstaged changes: Stage and Discard, and Stash too when `stash` is set. Stash is left out
    /// while a Git operation is unfinished, as stashing is refused then.
    StageAndDiscard { stash: bool },
    /// Staged changes: Unstage.
    Unstage,
}

/// What a run of changed lines' button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockAction {
    Stage,
    Unstage,
    Discard,
    Stash,
}

/// What happened in the diff view this frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffResponse {
    /// The added or removed line the pointer pressed on, if any.
    pub clicked: Option<usize>,
    /// Whether `DiffOptions::selected` changed this frame.
    pub selection_changed: bool,
    /// How many places the find query matches.
    pub match_count: usize,
    /// The line holding the current match, if there is one.
    pub current_match_line: Option<usize>,
    /// A button pressed on a run of changed lines, with the lines it applies to.
    pub block_action: Option<(BlockAction, BTreeSet<usize>)>,
}

/// Shows the diff without a find bar, keeping no state. Use [`show_with`] for the full view.
pub fn show(ui: &mut Ui, content: &DiffContent, split: bool) {
    let mut options = DiffOptions { split, ..Default::default() };
    show_inner(ui, content, &mut options, false);
}

/// Shows the diff with its find bar, and lets the user select lines when `options.selectable`
/// is set. Returns what the user did, so the caller can act on it.
pub fn show_with(ui: &mut Ui, content: &DiffContent, options: &mut DiffOptions) -> DiffResponse {
    show_inner(ui, content, options, true)
}

fn show_inner(ui: &mut Ui, content: &DiffContent, options: &mut DiffOptions, find_bar: bool) -> DiffResponse {
    let mut response = DiffResponse::default();
    if content.lines.is_empty() || content.is_empty() {
        ui.centered_and_justified(|ui| ui.label(RichText::new(tr("No changes to show")).weak()));
        return response;
    }
    let drag_id = Id::unique(("diff-selection-drag", content.title.as_str()));
    if !ui.input(|input| input.pointer.primary_down()) {
        ui.ctx().data_mut(|data| data.remove::<Option<bool>>(drag_id));
    }

    let (occurrences, scroll_to) = if find_bar { find_bar_row(ui, content, options) } else { (Vec::new(), None) };
    response.match_count = occurrences.len();
    response.current_match_line = occurrences.get(options.find.current).map(|occurrence| occurrence.line);

    // Words takes the place of the side-by-side layout while it is on.
    let words = options.words;
    // Beside an empty column, a new or deleted file's lines would have half the room; and a
    // narrow panel leaves each side too little room to read.
    let split = !words && options.split && !content.is_one_sided() && split_fits(ui.available_width());
    // Each changed line has a + (or −) button before its numbers while lines can be staged.
    let lead = if !words && options.selectable && options.block_buttons.is_some() { LINE_BUTTON } else { 0.0 };
    let style = Style::new(ui, content, split, lead);
    let word_heights = words.then(|| content.word_heights(ui.ctx(), &style.font, style.wrap_width, style.char_width));
    let rows = if words {
        content.word_plan().rows.len()
    } else if split {
        content.split.len()
    } else {
        content.lines.len()
    };
    // Where each row starts: as high as its line wraps, or a split row's longer side.
    let mut tops = Vec::with_capacity(rows + 1);
    let mut top = 0.0;
    for row in 0..rows {
        tops.push(top);
        top += if content.row_hidden(row, words, split) {
            0.0
        } else if let Some(heights) = &word_heights {
            style.measured_block_height(heights[row])
        } else if split {
            style.split_row_height(&content.split[row])
        } else {
            style.unified_row_height(row)
        };
    }
    tops.push(top);
    let row_of_line = |line: usize| if words { content.word_plan().row_of_line[line] } else { content.row_of(line, split) };
    // The scroll bar stays visible, so a long diff never looks cut off at the panel's edge.
    let mut area = ScrollArea::both()
        .id_salt(("diff", content.title.as_str(), split))
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if let Some(line) = scroll_to {
        // Scroll so the match sits a little above the middle of the viewport.
        let row = row_of_line(line);
        area = area.vertical_scroll_offset((tops[row] - ui.available_height() * 0.4).max(0.0));
    }
    // A click on the change overview last frame asks for this offset.
    let jump_id = Id::unique(("diff overview jump", content.title.as_str(), split));
    if let Some(offset) = ui.ctx().data_mut(|data| data.remove_temp::<f32>(jump_id)) {
        area = area.vertical_scroll_offset(offset.max(0.0));
    }
    if split {
        split_headings(ui, &style);
    }
    // Words shows no line buttons, as its rows are not single lines.
    let buttons = options.block_buttons.filter(|_| options.selectable && !words);
    let view = View { content, occurrences: &occurrences, current: options.find.current, split, style, drag_id, buttons };
    ui.scope(|ui| {
        // Rows are placed at computed heights, so no spacing may sit between them.
        ui.spacing_mut().item_spacing.y = 0.0;
        // A solid scroll bar, rather than one that only appears on hover, shows whenever a
        // long diff continues past the panel.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let output = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.allocate_rect(Rect::from_min_size(origin, vec2(view.style.total, tops[rows])), Sense::hover());
            // The rows that overlap the visible part of the diff.
            let first = tops.partition_point(|top| *top <= viewport.min.y).saturating_sub(1);
            let last = tops.partition_point(|top| *top < viewport.max.y).min(rows);
            for row in first..last {
                // Hidden headers take no room and draw nothing.
                if tops[row + 1] <= tops[row] {
                    continue;
                }
                let rect = Rect::from_min_size(origin + vec2(0.0, tops[row]), vec2(view.style.total, tops[row + 1] - tops[row]));
                if words {
                    draw_word_row(ui, row, rect, &view);
                } else if split {
                    draw_split_row(ui, row, rect, &view, options, &mut response);
                } else {
                    draw_unified_row(ui, row, rect, &view, options, &mut response);
                }
            }
            // Drawn after the rows, so the buttons sit over the line they belong to. Every run of
            // changed lines whose first row is visible shows its buttons on that row.
            let mut drawn = Vec::new();
            if let Some(buttons) = buttons {
                for block in content.blocks() {
                    let Some(first_row) = block.iter().map(|&line| row_of_line(line)).min() else {
                        continue;
                    };
                    if first_row < first || first_row >= last {
                        continue;
                    }
                    // Within the row itself, so the buttons never cover the line below.
                    let height = (tops[first_row + 1] - tops[first_row]).min(view.style.row_height);
                    let area = Rect::from_min_max(
                        pos2(origin.x + viewport.min.x, origin.y + tops[first_row]),
                        // Clear of the scroll bar and the change overview beside it.
                        pos2(origin.x + viewport.max.x - 28.0, origin.y + tops[first_row] + height),
                    );
                    let builder = egui::UiBuilder::new()
                        .id_salt(("block buttons", first_row))
                        .max_rect(area)
                        .layout(egui::Layout::right_to_left(egui::Align::Center));
                    // A backing in the diff's own colour, so code beneath a long line never shows
                    // between or through the buttons.
                    let backing = ui.painter().add(egui::Shape::Noop);
                    let end = block.iter().map(|&line| row_of_line(line)).max().unwrap_or(first_row);
                    let active = ui.rect_contains_pointer(Rect::from_min_max(area.min, pos2(area.max.x, origin.y + tops[end + 1])))
                        || !block.is_disjoint(&options.selected);
                    let shown = ui.scope_builder(builder, |ui| block_buttons(ui, buttons, active)).inner;
                    // The line under the buttons: the right side's in a split diff, where an empty
                    // side is shaded.
                    let under = if split {
                        match content.split[first_row] {
                            SplitRow::Pair { right: Some(line), .. } => line_background(content.lines[line].kind, &view.style.colors),
                            _ => Some(view.style.colors.subtle_bg),
                        }
                    } else {
                        block.iter().next().and_then(|&line| line_background(content.lines[line].kind, &view.style.colors))
                    };
                    let behind = shown.rect.expand2(vec2(4.0, 0.0));
                    let mut shapes = vec![egui::Shape::rect_filled(behind, 0.0, ui.visuals().panel_fill)];
                    shapes.extend(under.map(|color| egui::Shape::rect_filled(behind, 0.0, color)));
                    ui.painter().set(backing, egui::Shape::Vec(shapes));
                    drawn.push(shown.rect);
                    if let Some(action) = shown.action {
                        response.block_action = Some((action, block.clone()));
                    }
                }
            }
            // Where the buttons are, so a press on them does not also select the line beneath.
            ui.ctx().data_mut(|data| data.insert_temp(view.drag_id.with("block buttons"), drawn));
        });
        if !words {
            let kinds: Vec<Option<Change>> = (0..rows).map(|row| row_change(content, split, row)).collect();
            if let Some(offset) = overview(ui, output.inner_rect, output.state.clamped_offset().y, &tops, &kinds, &view.style.colors) {
                ui.ctx().data_mut(|data| data.insert_temp(jump_id, offset));
                ui.ctx().request_repaint();
            }
        }
    });
    response
}

/// What a row of the diff changes, for the overview: lines added, lines removed, or both side by
/// side. Context, headers, and banners change nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Added,
    Removed,
    Replaced,
}

fn row_change(content: &DiffContent, split: bool, row: usize) -> Option<Change> {
    let kind = |line: usize| content.lines[line].kind;
    if split {
        match content.split[row] {
            SplitRow::Pair { left: Some(left), right: Some(right) }
                if kind(left) == DiffLineKind::Deletion && kind(right) == DiffLineKind::Addition =>
            {
                Some(Change::Replaced)
            }
            SplitRow::Pair { left: Some(left), .. } if kind(left) == DiffLineKind::Deletion => Some(Change::Removed),
            SplitRow::Pair { right: Some(right), .. } if kind(right) == DiffLineKind::Addition => Some(Change::Added),
            _ => None,
        }
    } else {
        match kind(row) {
            DiffLineKind::Addition => Some(Change::Added),
            DiffLineKind::Deletion => Some(Change::Removed),
            _ => None,
        }
    }
}

/// The "Before" and "After" headings above a side-by-side diff's two columns.
fn split_headings(ui: &mut Ui, style: &Style) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let font = FontId::proportional(11.5);
    let muted = style.colors.muted;
    for (index, (glyph, text, color)) in [
        (egui_phosphor::regular::MINUS_CIRCLE, tr("Before"), style.colors.removed),
        (egui_phosphor::regular::PLUS_CIRCLE, tr("After"), style.colors.added),
    ]
    .into_iter()
    .enumerate()
    {
        let left = rect.left() + index as f32 * (style.half + SPLIT_GAP) + 10.0;
        let galley = ui.painter().layout_no_wrap(glyph.to_string(), font.clone(), color);
        let width = galley.size().x;
        ui.painter().galley(pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
        ui.painter().text(pos2(left + width + 5.0, rect.center().y), Align2::LEFT_CENTER, text, font.clone(), muted);
    }
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, style.colors.border));
}

/// Paints the change overview down the diff's right edge, beside the scroll bar: a mark for each
/// run of changed rows and a band for the part on screen. Returns the scroll offset a click or
/// drag on it asks for. Nothing is drawn when the whole diff fits.
fn overview(ui: &Ui, inner: Rect, offset: f32, tops: &[f32], kinds: &[Option<Change>], colors: &theme::Colors) -> Option<f32> {
    let total = *tops.last()?;
    if total <= inner.height() + 1.0 || kinds.iter().all(Option::is_none) {
        return None;
    }
    let strip = Rect::from_min_max(pos2(inner.right() - 22.0, inner.top() + 2.0), pos2(inner.right() - 15.0, inner.bottom() - 2.0));
    let scale = strip.height() / total;
    let painter = ui.painter();
    painter.rect_filled(strip.expand2(vec2(1.0, 0.0)), 3.0, colors.border.gamma_multiply(0.35));
    let mut row = 0;
    while row < kinds.len() {
        let Some(change) = kinds[row] else {
            row += 1;
            continue;
        };
        let start = row;
        while row < kinds.len() && kinds[row] == Some(change) {
            row += 1;
        }
        let top = strip.top() + tops[start] * scale;
        let bottom = (strip.top() + tops[row] * scale).max(top + 2.0);
        let mark = Rect::from_x_y_ranges(strip.x_range(), top..=bottom);
        match change {
            Change::Added => {
                painter.rect_filled(mark, 1.0, colors.added);
            }
            Change::Removed => {
                painter.rect_filled(mark, 1.0, colors.removed);
            }
            Change::Replaced => {
                let (left, right) = mark.split_left_right_at_fraction(0.5);
                painter.rect_filled(left, 1.0, colors.removed);
                painter.rect_filled(right, 1.0, colors.added);
            }
        }
    }
    let seen = Rect::from_x_y_ranges(
        strip.expand2(vec2(2.0, 0.0)).x_range(),
        (strip.top() + offset * scale)..=(strip.top() + (offset + inner.height()) * scale).min(strip.bottom()),
    );
    painter.rect_stroke(seen, 3.0, Stroke::new(1.0, colors.muted.gamma_multiply(0.7)), egui::StrokeKind::Outside);
    let response = ui.interact(strip.expand2(vec2(4.0, 0.0)), Id::unique("diff overview"), Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Changes in this file; click to jump"));
    let pointer = response.interact_pointer_pos().filter(|_| response.clicked() || response.dragged())?;
    Some((pointer.y - strip.top()) / scale - inner.height() / 2.0)
}

/// The buttons drawn on a run of changed lines and the one pressed, if any.
struct ShownButtons {
    rect: Rect,
    action: Option<BlockAction>,
}

/// Draws a run of changed lines' buttons from the right as framed buttons. Stage and Unstage are
/// primary, Stash is neutral, and Discard is neutral with destructive text and outline.
fn block_buttons(ui: &mut Ui, buttons: BlockButtons, active: bool) -> ShownButtons {
    let c = theme::of(ui);
    let mut action = None;
    let neutral = ui.visuals().widgets.inactive.weak_bg_fill;
    let frame = ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding = vec2(7.0, 0.0);
        ui.spacing_mut().interact_size.y = (ui.max_rect().height() - 1.0).max(12.0);
        // Laid out from the right, so the last added is leftmost.
        let choices: Vec<(BlockAction, &str, &str, &str)> = match buttons {
            BlockButtons::StageAndDiscard { stash } => {
                let mut choices = vec![
                    (
                        BlockAction::Discard,
                        icon::ARROW_COUNTER_CLOCKWISE,
                        tr("Discard"),
                        tr("Discard this change from the file. You can undo it."),
                    ),
                    (BlockAction::Stage, icon::PLUS, tr("Stage"), tr("Stage this change")),
                ];
                if stash {
                    choices
                        .insert(1, (BlockAction::Stash, icon::ARCHIVE, tr("Stash"), tr("Stash this change and remove it from the file")));
                }
                choices
            }
            BlockButtons::Unstage => vec![(BlockAction::Unstage, icon::MINUS, tr("Unstage"), tr("Unstage this change"))],
        };
        for &(choice, glyph, label, tip) in &choices {
            let text = RichText::new(if matches!(choice, BlockAction::Stage | BlockAction::Unstage) {
                format!("{glyph} {label}")
            } else {
                glyph.to_string()
            })
            .size(11.);

            let (text, fill, stroke) = match choice {
                BlockAction::Stage | BlockAction::Unstage if active => (text.color(c.accent_text), c.accent, c.accent),
                BlockAction::Discard if active => (text.color(c.removed), neutral, c.removed.gamma_multiply(0.6)),
                _ => (text, neutral, c.border),
            };
            let button = egui::Button::new(text).fill(fill).stroke(Stroke::new(1.0, stroke)).corner_radius(5.0);
            let button = ui.add(button).on_hover_text(tip);
            let name = tr_fmt!("{label} this change", label = label);
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if button.clicked() {
                action = Some(choice);
            }
        }
    });
    ShownButtons { rect: frame.response.rect, action }
}

/// Sizes and colours that stay the same for every row of one frame.
struct Style {
    font: FontId,
    colors: theme::Colors,
    text: Color32,
    muted: Color32,
    /// Width of one line-number column.
    gutter: f32,
    /// Width of the column before the line numbers that holds each changed line's + or −
    /// button; zero when lines cannot be staged.
    lead: f32,
    row_height: f32,
    /// Width of the whole diff, at least the width of its widest line.
    total: f32,
    /// Width of one side of a split diff.
    half: f32,
    /// The columns of text that fit before a line wraps: on one side of a split diff, or
    /// across the unified view.
    wrap_columns: Option<usize>,
    /// Width of the text, where its lines wrap.
    wrap_width: f32,
    /// Width of one monospace column.
    char_width: f32,
    /// Each line of the diff laid out at that width.
    rows: std::sync::Arc<Vec<Measured>>,
    /// Whether the dark theme is in use, which picks the syntax colours.
    dark: bool,
}

impl Style {
    fn new(ui: &Ui, content: &DiffContent, split: bool, lead: f32) -> Self {
        let font = TextStyle::Monospace.resolve(ui.style());
        let char_width = ui.ctx().fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
        let gutter = NUMBER_COLUMNS * char_width + PADDING;
        let available = (ui.available_width() - SCROLLBAR_ALLOWANCE).max(0.0);
        // Text wraps to the room it has, down to a narrow minimum below which the view scrolls.
        let minimum_text = MIN_WRAP_COLUMNS as f32 * char_width + 2.0 * PADDING;
        let (total, half, gutters) = if split {
            let half = ((available - SPLIT_GAP) / 2.0).max(lead + gutter + minimum_text);
            (2.0 * half + SPLIT_GAP, half, 1.0)
        } else {
            let total = available.max(lead + 2.0 * gutter + minimum_text);
            (total, total, 2.0)
        };
        let wrap_width = (half - lead - gutters * gutter - 2.0 * PADDING).max(char_width);
        let wrap_columns = Some(((wrap_width / char_width).floor() as usize).max(1));
        let rows = content.rows_at(ui.ctx(), &font, wrap_width, char_width);
        Self {
            font,
            colors: theme::of(ui),
            text: ui.visuals().text_color(),
            muted: ui.visuals().weak_text_color(),
            gutter,
            lead,
            row_height: ui.text_style_height(&TextStyle::Monospace) + 2.0,
            total,
            half,
            wrap_columns,
            wrap_width,
            char_width,
            rows,
            dark: ui.visuals().dark_mode,
        }
    }

    /// How many rows of text `line` wraps onto.
    fn wrapped_lines(&self, line: usize) -> usize {
        self.rows.get(line).map_or(1, |measured| measured.rows)
    }

    /// How tall `line`'s wrapped text is, at least one row.
    fn text_height(&self, line: usize) -> f32 {
        self.rows.get(line).map_or(0.0, |measured| measured.height).max(self.row_height - 2.0)
    }

    /// The height of a unified row: its line, wrapped.
    fn unified_row_height(&self, line: usize) -> f32 {
        self.text_height(line) + 2.0
    }

    /// The height of a row whose wrapped text was measured as `measured`.
    fn measured_block_height(&self, measured: Measured) -> f32 {
        measured.height.max(self.row_height - 2.0) + 2.0
    }

    /// The height of a split row: its longer side, wrapped.
    fn split_row_height(&self, row: &SplitRow) -> f32 {
        match *row {
            SplitRow::Banner(_) => self.row_height,
            SplitRow::Pair { left, right } => {
                [left, right].into_iter().flatten().map(|line| self.text_height(line)).fold(self.row_height - 2.0, f32::max) + 2.0
            }
        }
    }
}

/// Everything a row needs to be drawn.
struct View<'a> {
    content: &'a DiffContent,
    occurrences: &'a [Occurrence],
    current: usize,
    split: bool,
    style: Style,
    drag_id: Id,
    /// What each changed line's button does, when lines can be staged.
    buttons: Option<BlockButtons>,
}

impl View<'_> {
    /// Colours and ranges for the parts of a line that stand out: changed words, then matches.
    /// Later ranges paint over earlier ones.
    fn spans(&self, line: usize) -> Vec<(Range<usize>, Color32)> {
        let colors = self.style.colors;
        let mut spans = Vec::new();
        if let Some(change) = self.content.highlights.get(&line) {
            if !change.changed.is_empty() {
                // The sign before the content is one byte, so the changed text starts after it.
                let start = 1 + change.prefix.len();
                let word =
                    if self.content.lines[line].kind == DiffLineKind::Deletion { colors.removed_word_bg } else { colors.added_word_bg };
                spans.push((start..start + change.changed.len(), word));
            }
        }
        let first = self.occurrences.partition_point(|occurrence| occurrence.line < line);
        for (offset, occurrence) in self.occurrences[first..].iter().take_while(|occurrence| occurrence.line == line).enumerate() {
            let strong = first + offset == self.current;
            let color = tint(colors.warning, if strong { 170 } else { 70 });
            spans.push((occurrence.range.clone(), color));
        }
        spans
    }

    /// Paints one line into `rect`, with a number column for each entry in `numbers`.
    fn paint_line(&self, ui: &Ui, rect: Rect, line: usize, numbers: &[Option<usize>], selected: bool, wrap: bool) {
        name_line(ui, rect, self, line);
        let painter = ui.painter().with_clip_rect(rect);
        let colors = self.style.colors;
        let diff_line = &self.content.lines[line];
        let background = line_background(diff_line.kind, &colors);
        // A side whose line is shorter than its partner's tints only its own rows; the rest of
        // the row is filler, so a one-line deletion does not look like a longer one.
        let own = if wrap { self.style.unified_row_height(line).min(rect.height()) } else { rect.height() };
        let rect_own = Rect::from_min_size(rect.min, vec2(rect.width(), own));
        if own < rect.height() {
            painter.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.top() + own), rect.max), 0.0, colors.subtle_bg);
        }
        if let Some(background) = background {
            painter.rect_filled(rect_own, 0.0, background);
        }
        if selected {
            painter.rect_filled(rect_own, 0.0, tint(colors.accent, 48));
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(SELECTION_BAR, own)), 0.0, colors.accent);
        }
        // Numbers sit beside the first line of text, which is centred in a single-line row.
        let first_line_center = rect.top() + self.style.row_height / 2.0;
        for (column, number) in numbers.iter().enumerate() {
            if let Some(number) = number {
                let x = rect.left() + self.style.lead + (column + 1) as f32 * self.style.gutter - PADDING / 2.0;
                painter.text(
                    pos2(x, first_line_center),
                    Align2::RIGHT_CENTER,
                    number.to_string(),
                    self.style.font.clone(),
                    self.style.muted,
                );
            }
        }
        let text_color = match diff_line.kind {
            DiffLineKind::Hunk => colors.modified,
            DiffLineKind::Metadata => self.style.muted,
            _ => self.style.text,
        };
        // A file header too long for its row loses the middle of its paths rather than the end,
        // so the file's name stays whole.
        let columns = (wrap_width_of(diff_line.kind, self.style.wrap_width, self.style.char_width) / self.style.char_width + 0.01) as usize;
        let elided = (wrap && diff_line.kind == DiffLineKind::Metadata).then(|| elide_header(&diff_line.text, columns)).flatten();
        // Code is coloured by its language, unless a header is elided or the line is not code.
        let syntax_spans = self.content.syntax.line_spans(ui.ctx(), &self.content.lines, line, self.style.dark);
        let syntax_line: &[syntax::Span] = syntax_spans.as_ref().map_or(&[], |(spans, index)| spans[*index].as_slice());
        let banner = self.content.file_banner(line);
        if banner.is_some() {
            // A file's banner in a diff of several files: a band naming the file, with a rule
            // above it to separate it from the previous file.
            painter.rect_filled(rect_own, 0.0, colors.subtle_bg);
            if line > 0 {
                painter.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, colors.border));
            }
        }
        let mut job = match (&elided, banner) {
            (_, Some(path)) => {
                let font = FontId::proportional(self.style.font.size);
                let mut job = layout(&format!("{} {path}", icon::FILE), &font, self.style.text, &[], &[]);
                job.wrap.max_rows = 1;
                job.wrap.overflow_character = Some('…');
                job
            }
            (Some(text), None) => layout(text, &self.style.font, text_color, &[], &[]),
            (None, None) => layout(&diff_line.text, &self.style.font, text_color, &self.spans(line), syntax_line),
        };
        if wrap {
            // Lines wrap between words where they can, as measured for the row heights.
            wrap_line(&mut job, diff_line.kind, self.style.wrap_width, self.style.char_width);
        }
        let galley = painter.layout_job(job);
        let x = rect.left()
            + self.style.lead
            + numbers.len() as f32 * self.style.gutter
            + PADDING
            + text_offset(diff_line.kind, self.style.char_width);
        let y = first_line_center - (self.style.row_height - 2.0) / 2.0;
        painter.galley(pos2(x, y), galley, text_color);
    }

    /// Paints a merged word row into `rect`, with the old and new line numbers in its gutters.
    fn paint_merged(&self, ui: &Ui, rect: Rect, numbers: [Option<usize>; 2], segments: &[WordSegment]) {
        let painter = ui.painter().with_clip_rect(rect);
        let first_line_center = rect.top() + self.style.row_height / 2.0;
        for (column, number) in numbers.iter().enumerate() {
            if let Some(number) = number {
                let x = rect.left() + self.style.lead + (column + 1) as f32 * self.style.gutter - PADDING / 2.0;
                painter.text(
                    pos2(x, first_line_center),
                    Align2::RIGHT_CENTER,
                    number.to_string(),
                    self.style.font.clone(),
                    self.style.muted,
                );
            }
        }
        let mut job = merged_job(segments, &self.style.font, &self.style.colors, self.style.text);
        // Words wrap between the words of the merged text, at the width code wraps to.
        wrap_line(&mut job, DiffLineKind::Context, self.style.wrap_width, self.style.char_width);
        let galley = painter.layout_job(job);
        let x = rect.left() + self.style.lead + numbers.len() as f32 * self.style.gutter + PADDING;
        let y = first_line_center - (self.style.row_height - 2.0) / 2.0;
        painter.galley(pos2(x, y), galley, self.style.text);
    }

    /// Paints an empty half of a split row, where the other side has no counterpart.
    fn paint_empty(&self, ui: &Ui, rect: Rect) {
        ui.painter().rect_filled(rect, 0.0, self.style.colors.subtle_bg);
    }
}

/// Draws one row of a word diff into `rect`: a plain line as the unified view draws it, or a
/// merged row with its changed words marked. Word rows are not selectable.
fn draw_word_row(ui: &mut Ui, row: usize, rect: Rect, view: &View) {
    match &view.content.word_plan().rows[row] {
        WordRow::Context(line) | WordRow::Other(line) => {
            let diff_line = &view.content.lines[*line];
            let numbers = [diff_line.old_number, diff_line.new_number];
            view.paint_line(ui, rect, *line, &numbers, false, true);
        }
        WordRow::Merged { old_line, new_line, segments, .. } => {
            // The row's text is painted, not a widget, so its label says which words changed.
            let label = ui.interact(rect, view.drag_id.with(("word row", row)), Sense::hover());
            label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, word_label(segments)));
            view.paint_merged(ui, rect, [*old_line, *new_line], segments);
        }
    }
}

/// Gives a painted line a label for screen readers, such as "Added line 12: fn main() {". The
/// text is painted rather than a widget, so this hover-only widget carries it. The label is built
/// only while a screen reader listens.
fn name_line(ui: &Ui, rect: Rect, view: &View, line: usize) {
    let response = ui.interact(rect, view.drag_id.with(("line text", line)), Sense::hover());
    let label = || match view.content.file_banner(line) {
        Some(path) => path.to_string(),
        None => line_label(&view.content.lines[line]),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label()));
}

/// What a screen reader says for one line of a diff: its kind, its number, then its text.
fn line_label(line: &DiffLine) -> String {
    let (kind, number) = match line.kind {
        DiffLineKind::Hunk => return hunk_label(&line.text),
        DiffLineKind::Metadata => return line.text.clone(),
        DiffLineKind::Addition => (tr("Added line"), line.new_number),
        DiffLineKind::Deletion => (tr("Removed line"), line.old_number),
        DiffLineKind::Context => (tr("Line"), line.new_number.or(line.old_number)),
    };
    // The text keeps the diff's marker in front of the code: "+", "-" or a space.
    let code = line.text.strip_prefix(['+', '-', ' ']).unwrap_or(&line.text);
    match number {
        Some(number) => tr_fmt!("{kind} {number}: {code}", kind = kind, number = number, code = code),
        None => tr_fmt!("{kind}: {code}", kind = kind, code = code),
    }
}

/// "Hunk at lines 10 to 20" for a header such as "@@ -8,3 +10,11 @@", from its new-file range.
fn hunk_label(header: &str) -> String {
    let range = header.split_whitespace().find_map(|token| token.strip_prefix('+')).unwrap_or_default();
    let mut parts = range.split(',');
    let start = parts.next().and_then(|start| start.parse::<usize>().ok());
    let count = parts.next().and_then(|count| count.parse::<usize>().ok()).unwrap_or(1);
    match start {
        Some(start) if count > 1 => tr_fmt!("Hunk at lines {start} to {end}", start = start, end = start + count - 1),
        Some(start) => tr_fmt!("Hunk at line {start}", start = start),
        None => header.to_string(),
    }
}

/// The text of a merged row for screen readers: removed words in brackets after "removed",
/// added words after "added".
fn word_label(segments: &[WordSegment]) -> String {
    segments
        .iter()
        .map(|segment| match segment.kind {
            WordKind::Same => segment.text.clone(),
            WordKind::Removed => tr_fmt!("[removed: {text}]", text = segment.text),
            WordKind::Added => tr_fmt!("[added: {text}]", text = segment.text),
        })
        .collect()
}

/// The text of a merged row: removed words struck through in red on a red tint, added words in
/// green on a green tint, and unchanged words in the normal colour.
fn merged_job(segments: &[WordSegment], font: &FontId, colors: &theme::Colors, text: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for segment in segments {
        let (color, background, strikethrough) = match segment.kind {
            WordKind::Same => (text, Color32::TRANSPARENT, Stroke::NONE),
            WordKind::Removed => (colors.removed, colors.removed_word_bg, Stroke::new(1.0, colors.removed)),
            WordKind::Added => (colors.added, colors.added_word_bg, Stroke::NONE),
        };
        let format = TextFormat { font_id: font.clone(), color, background, expand_bg: -1.0, strikethrough, ..Default::default() };
        job.append(&segment.text.replace('\t', &" ".repeat(TAB_COLUMNS)), 0.0, format);
    }
    job
}

/// Draws one unified line into `row_rect`, handling pointer selection on changed lines.
fn draw_unified_row(ui: &mut Ui, line: usize, row_rect: Rect, view: &View, options: &mut DiffOptions, response: &mut DiffResponse) {
    let selected = select_by_pointer(ui, view, row_rect, line, options, response);
    let diff_line = &view.content.lines[line];
    let numbers = [diff_line.old_number, diff_line.new_number];
    view.paint_line(ui, row_rect, line, &numbers, selected, true);
    line_button(ui, view, row_rect, line, response);
}

/// Draws one row of a split diff into `row_rect`, each side wrapping its long lines.
fn draw_split_row(ui: &mut Ui, row: usize, row_rect: Rect, view: &View, options: &mut DiffOptions, response: &mut DiffResponse) {
    match view.content.split[row] {
        // Banners line up with the text beside the line numbers rather than the pane's edge.
        SplitRow::Banner(line) => view.paint_line(ui, row_rect, line, &[None], false, false),
        SplitRow::Pair { left, right } => {
            let height = row_rect.height();
            let left_rect = Rect::from_min_size(row_rect.min, vec2(view.style.half, height));
            let right_rect =
                Rect::from_min_size(pos2(row_rect.left() + view.style.half + SPLIT_GAP, row_rect.top()), vec2(view.style.half, height));
            match left {
                Some(line) => {
                    let selected = select_by_pointer(ui, view, left_rect, line, options, response);
                    let number = view.content.lines[line].old_number;
                    view.paint_line(ui, left_rect, line, &[number], selected, true);
                    line_button(ui, view, left_rect, line, response);
                }
                None => view.paint_empty(ui, left_rect),
            }
            match right {
                Some(line) => {
                    let selected = select_by_pointer(ui, view, right_rect, line, options, response);
                    let number = view.content.lines[line].new_number;
                    view.paint_line(ui, right_rect, line, &[number], selected, true);
                    line_button(ui, view, right_rect, line, response);
                }
                None => view.paint_empty(ui, right_rect),
            }
            let divider = row_rect.left() + view.style.half + SPLIT_GAP / 2.0;
            ui.painter().vline(divider, row_rect.y_range(), Stroke::new(1.0, view.style.colors.border));
        }
    }
}

/// Draws a changed line's button before its numbers: + to stage the line in an unstaged diff,
/// − to unstage it in a staged one. It is faint until the pointer is on the line.
fn line_button(ui: &mut Ui, view: &View, rect: Rect, line: usize, response: &mut DiffResponse) {
    let diff_line = &view.content.lines[line];
    let Some(buttons) = view.buttons.filter(|_| view.style.lead > 0.0) else { return };
    if !matches!(diff_line.kind, DiffLineKind::Addition | DiffLineKind::Deletion) {
        return;
    }
    let (glyph, action, verb) = match buttons {
        BlockButtons::StageAndDiscard { .. } => (icon::PLUS, BlockAction::Stage, tr("Stage")),
        BlockButtons::Unstage => (icon::MINUS, BlockAction::Unstage, tr("Unstage")),
    };
    let area = Rect::from_min_size(rect.min, vec2(view.style.lead, view.style.row_height));
    let button = ui.interact(area, view.drag_id.with(("line button", line)), Sense::click());
    let number = diff_line.new_number.or(diff_line.old_number).unwrap_or(line);
    let name = tr_fmt!("{verb} line {number}", verb = verb, number = number);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    let colors = view.style.colors;
    let line_hovered = ui.rect_contains_pointer(rect);
    // Quiet until the pointer is on the line, so a long run of changes is not a column of
    // buttons; still visible, so the hint above it has something to point at.
    let color = if button.hovered() {
        colors.accent_text
    } else if line_hovered {
        colors.accent
    } else {
        view.style.muted.gamma_multiply(0.55)
    };
    if button.hovered() {
        ui.painter().rect_filled(area.shrink(2.0), 4.0, colors.accent);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    ui.painter().text(area.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(12.0), color);
    let button = button.on_hover_text(tr_fmt!("{verb} this line", verb = verb));
    if button.clicked() {
        response.block_action = Some((action, BTreeSet::from([line])));
    }
}

fn allocate_row(ui: &mut Ui, width: f32, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    rect
}

/// Applies a press or drag on one line to the selection, and reports whether the line is now
/// selected. Only added and removed lines can be selected.
fn select_by_pointer(ui: &Ui, view: &View, rect: Rect, line: usize, options: &mut DiffOptions, response: &mut DiffResponse) -> bool {
    let is_change = matches!(view.content.lines[line].kind, DiffLineKind::Addition | DiffLineKind::Deletion);
    if !options.selectable || !is_change {
        return false;
    }
    let (pressed, down, pointer) =
        ui.input(|input| (input.pointer.primary_pressed(), input.pointer.primary_down(), input.pointer.interact_pos()));
    // A press on a run's buttons is for the button, not the line beneath it.
    let buttons: Vec<Rect> = ui.ctx().data(|data| data.get_temp::<Vec<Rect>>(view.drag_id.with("block buttons"))).unwrap_or_default();
    let inside = pointer.is_some_and(|position| {
        rect.contains(position) && position.x >= rect.left() + view.style.lead && !buttons.iter().any(|area| area.contains(position))
    });
    if inside {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let drag: Option<bool> = ui.ctx().data(|data| data.get_temp::<Option<bool>>(view.drag_id)).flatten();
    if let Some(mode) = drag {
        if down && inside {
            response.selection_changed |= set_selected(options, line, mode);
        }
    } else if pressed && inside {
        // A press decides what the whole drag will do: select if the line starts unselected.
        let mode = !options.selected.contains(&line);
        response.selection_changed |= set_selected(options, line, mode);
        response.clicked = Some(line);
        ui.ctx().data_mut(|data| data.insert_temp(view.drag_id, Some(mode)));
    }
    options.selected.contains(&line)
}

fn set_selected(options: &mut DiffOptions, line: usize, selected: bool) -> bool {
    if selected {
        options.selected.insert(line)
    } else {
        options.selected.remove(&line)
    }
}

/// Draws the find bar and handles its controls. Returns the matches for this frame and the line
/// to scroll to, if navigation moved.
fn find_bar_row(ui: &mut Ui, content: &DiffContent, options: &mut DiffOptions) -> (Vec<Occurrence>, Option<usize>) {
    let mut occurrences = content_occurrences(content, &options.find.query);
    let mut scroll_to = None;
    let muted = theme::of(ui).muted;
    ui.horizontal(|ui| {
        // Inset like the staging hint above it, so the two line up.
        ui.add_space(14.0);
        // A fixed identity: the staging hint above appears once the review loads, and an
        // identity taken from the layout would move the field and drop its focus.
        let edit = widgets::search_input_with_id(ui, "diff-find", &mut options.find.query, tr("Find in diff"), 180.0);
        edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, tr("Find in diff")));
        // Command-F (Ctrl-F elsewhere) jumps to the search field, as in the Mac app.
        if ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F))) {
            edit.request_focus();
        }
        if edit.changed() {
            occurrences = content_occurrences(content, &options.find.query);
            options.find.current = 0;
            scroll_to = occurrences.first().map(|occurrence| occurrence.line);
        }
        let count = occurrences.len();
        if !options.find.query.is_empty() {
            let label = if count == 0 {
                tr("No matches").to_string()
            } else {
                tr_fmt!("{current} of {count}", current = options.find.current.min(count - 1) + 1, count = count)
            };
            ui.label(RichText::new(label).color(muted));
        }
        let previous = widgets::icon_button(ui, icon::CARET_UP, tr("Previous match (Shift+Enter)"), count > 0).clicked();
        let next = widgets::icon_button(ui, icon::CARET_DOWN, tr("Next match (Enter)"), count > 0).clicked();
        let enter = (edit.has_focus() || edit.lost_focus()) && ui.input(|input| input.key_pressed(Key::Enter));
        let backwards = previous || (enter && ui.input(|input| input.modifiers.shift));
        if (next || previous || enter) && count > 0 {
            let current = options.find.current.min(count - 1) as isize;
            let step = if backwards { -1 } else { 1 };
            let target = (current + step).rem_euclid(count as isize) as usize;
            options.find.current = target;
            scroll_to = Some(occurrences[target].line);
        }
    });
    (occurrences, scroll_to)
}

/// A case-insensitive match of the find query within one line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Occurrence {
    line: usize,
    range: Range<usize>,
}

/// Matches of `query` in the lines the view shows as written; file headers are left out.
fn content_occurrences(content: &DiffContent, query: &str) -> Vec<Occurrence> {
    let mut found = find_occurrences(&content.lines, query);
    found.retain(|occurrence| content.headers.get(occurrence.line) == Some(&Header::Shown));
    found
}

fn find_occurrences(lines: &[DiffLine], query: &str) -> Vec<Occurrence> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (line, diff_line) in lines.iter().enumerate() {
        for range in matches_in(&diff_line.text, query) {
            found.push(Occurrence { line, range });
        }
    }
    found
}

/// Byte ranges of the non-overlapping, case-insensitive matches of `query` in `text`.
fn matches_in(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // Each lowercased character, with the bytes of the original character it came from.
    let mut folded: Vec<(usize, usize, char)> = Vec::new();
    for (start, ch) in text.char_indices() {
        let end = start + ch.len_utf8();
        folded.extend(ch.to_lowercase().map(|lower| (start, end, lower)));
    }
    let mut found = Vec::new();
    let mut index = 0;
    while index + needle.len() <= folded.len() {
        let matches = folded[index..index + needle.len()].iter().map(|(_, _, c)| *c).eq(needle.iter().copied());
        if matches {
            found.push(folded[index].0..folded[index + needle.len() - 1].1);
            index += needle.len();
        } else {
            index += 1;
        }
    }
    found
}

/// A text layout for one line: tabs drawn as spaces, a background behind each span, and the
/// syntax colour of each span in place of `color`. Both sets of spans are in byte offsets of
/// `text`, in order.
fn layout(text: &str, font: &FontId, color: Color32, spans: &[(Range<usize>, Color32)], syntax: &[syntax::Span]) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut run = String::new();
    let mut run_style: Option<(Option<Color32>, Color32)> = None;
    // The syntax span that may hold the current character; spans only move forward.
    let mut next_syntax = 0;
    for (offset, ch) in text.char_indices() {
        let background = spans.iter().rev().find(|(range, _)| range.contains(&offset)).map(|(_, color)| *color);
        while next_syntax < syntax.len() && syntax[next_syntax].0.end <= offset {
            next_syntax += 1;
        }
        let text_color = syntax.get(next_syntax).filter(|(range, _)| range.start <= offset).map_or(color, |(_, color)| *color);
        let style = (background, text_color);
        if run_style != Some(style) {
            if let Some(previous) = run_style {
                append_run(&mut job, &mut run, previous, font);
            }
            run_style = Some(style);
        }
        if ch == '\t' {
            run.push_str(&" ".repeat(TAB_COLUMNS));
        } else {
            run.push(ch);
        }
    }
    if let Some(previous) = run_style {
        append_run(&mut job, &mut run, previous, font);
    }
    job
}

fn append_run(job: &mut LayoutJob, run: &mut String, (background, color): (Option<Color32>, Color32), font: &FontId) {
    if run.is_empty() {
        return;
    }
    // Backgrounds stop just short of the row, so highlights on wrapped rows stay apart.
    let format = TextFormat {
        font_id: font.clone(),
        color,
        background: background.unwrap_or(Color32::TRANSPARENT),
        expand_bg: -1.0,
        ..Default::default()
    };
    job.append(run, 0.0, format);
    run.clear();
}

/// Width of the column holding each changed line's + or − button.
const LINE_BUTTON: f32 = 22.0;

/// The narrowest panel that shows a diff side by side; narrower, each side would wrap most
/// lines, so the diff is shown in one column.
pub const MIN_SPLIT_WIDTH: f32 = 560.0;

/// Whether a panel `width` points wide has room for a side-by-side diff.
pub fn split_fits(width: f32) -> bool {
    width >= MIN_SPLIT_WIDTH
}

/// The tint behind a whole line: green for added, red for removed, blue for a hunk header.
fn line_background(kind: DiffLineKind, colors: &theme::Colors) -> Option<Color32> {
    match kind {
        DiffLineKind::Addition => Some(colors.added_bg),
        DiffLineKind::Deletion => Some(colors.removed_bg),
        DiffLineKind::Hunk => Some(tint(colors.modified, 26)),
        DiffLineKind::Context | DiffLineKind::Metadata => None,
    }
}

/// The colour with its opacity replaced by `alpha`.
fn tint(color: Color32, alpha: u8) -> Color32 {
    let [red, green, blue, _] = color.to_array();
    Color32::from_rgba_unmultiplied(red, green, blue, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_case_insensitive_match_without_overlap() {
        assert_eq!(matches_in("Foo foo FOO", "foo"), vec![0..3, 4..7, 8..11]);
        assert_eq!(matches_in("aaaa", "aa"), vec![0..2, 2..4]);
        assert!(matches_in("text", "").is_empty());
    }

    #[test]
    fn match_ranges_are_byte_offsets_into_multibyte_text() {
        let text = "café Café";
        let found = matches_in(text, "café");
        assert_eq!(found.len(), 2);
        assert_eq!(&text[found[1].clone()], "Café");
    }

    #[test]
    fn merged_word_rows_are_as_tall_as_their_wrapped_text() {
        let long = "wrap ".repeat(80);
        let lines = vec![
            DiffLine { text: format!("-{long}old"), kind: DiffLineKind::Deletion, old_number: Some(1), new_number: None },
            DiffLine { text: format!("+{long}new"), kind: DiffLineKind::Addition, old_number: None, new_number: Some(1) },
        ];
        let content = DiffContent::new("prose.txt".to_string(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, false, 0.0);
            let heights = content.word_heights(ui.ctx(), &style.font, style.wrap_width, style.char_width);
            assert_eq!(heights.len(), 1, "the pair is one merged row");
            assert!(heights[0].rows > 1, "a 400-column line wraps on a 900-point view");
            assert!(style.measured_block_height(heights[0]) > style.row_height);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn split_rows_are_as_tall_as_the_wrapped_text() {
        let long = format!("-{}", "wrap ".repeat(80));
        let lines = vec![
            DiffLine { text: long.clone(), kind: DiffLineKind::Deletion, old_number: Some(1), new_number: None },
            DiffLine { text: "+short".to_string(), kind: DiffLineKind::Addition, old_number: None, new_number: Some(1) },
        ];
        let content = DiffContent::new("long.txt".to_string(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, true, 0.0);
            let row = content.split[content.row_of(0, true)];
            let wrapped = style.wrapped_lines(0);
            assert!(wrapped > 1, "a 400-column line wraps on half of a 900-point view");
            // The drawn text, with its highlight colours, wraps onto exactly the rows allowed for.
            let mut job = layout(&long, &style.font, Color32::RED, &[(3..9, Color32::BLUE)], &[]);
            job.wrap.max_width = style.wrap_width;
            let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
            assert_eq!(galley.rows.len(), wrapped);
            // The row is at least as tall as the drawn text, so no wrapped row is clipped.
            assert!(style.split_row_height(&row) >= galley.size().y + 1.0, "{} for {}", style.split_row_height(&row), galley.size().y);
            // Rows break between words: every row but the last ends with the space before a word.
            for row in &galley.rows[..galley.rows.len() - 1] {
                assert!(row.text().ends_with(' '), "{:?}", row.text());
            }
        });
        // No renderer takes the font texture here.
        output.textures_delta.clear();
    }

    #[test]
    fn lines_and_changed_words_are_coloured_by_kind() {
        for dark in [false, true] {
            let colors = theme::colors(dark);
            assert_eq!(line_background(DiffLineKind::Addition, &colors), Some(colors.added_bg));
            assert_eq!(line_background(DiffLineKind::Deletion, &colors), Some(colors.removed_bg));
            assert!(line_background(DiffLineKind::Hunk, &colors).is_some());
            assert_eq!(line_background(DiffLineKind::Context, &colors), None);
            assert_eq!(line_background(DiffLineKind::Metadata, &colors), None);
        }
        // A changed word inside a replaced line gets its side's word highlight.
        let lines = vec![
            DiffLine { text: "-let speed = 10".into(), kind: DiffLineKind::Deletion, old_number: Some(1), new_number: None },
            DiffLine { text: "+let speed = 12".into(), kind: DiffLineKind::Addition, old_number: None, new_number: Some(1) },
        ];
        let content = DiffContent::new("speed.rs".into(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 400.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, false, 0.0);
            let colors = style.colors;
            let view = View {
                content: &content,
                occurrences: &[],
                current: 0,
                split: false,
                style,
                drag_id: Id::unique("test-diff"),
                buttons: None,
            };
            let removed = view.spans(0);
            let added = view.spans(1);
            assert!(removed
                .iter()
                .any(|(range, color)| *color == colors.removed_word_bg && content.lines[0].text[range.clone()].contains('0')));
            assert!(added
                .iter()
                .any(|(range, color)| *color == colors.added_word_bg && content.lines[1].text[range.clone()].contains('2')));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn rust_code_gets_several_text_colours_on_one_line() {
        let lines = vec![
            DiffLine {
                text: "diff --git a/greeting.rs b/greeting.rs".into(),
                kind: DiffLineKind::Metadata,
                old_number: None,
                new_number: None,
            },
            DiffLine { text: "+++ b/greeting.rs".into(), kind: DiffLineKind::Metadata, old_number: None, new_number: None },
            DiffLine { text: "@@ -0,0 +1 @@".into(), kind: DiffLineKind::Hunk, old_number: None, new_number: None },
            DiffLine {
                text: "+let greeting = \"hello\"; // note".into(),
                kind: DiffLineKind::Addition,
                old_number: None,
                new_number: Some(1),
            },
        ];
        let content = DiffContent::new("greeting.rs".into(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 400.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let dark = ui.visuals().dark_mode;
            // A short file is coloured as soon as the line is first asked for.
            let (spans, index) = content.syntax.line_spans(ui.ctx(), &content.lines, 3, dark).expect("a Rust hunk is coloured");
            let font = egui::TextStyle::Monospace.resolve(ui.style());
            let job = layout(&content.lines[3].text, &font, Color32::RED, &[], &spans[index]);
            let colours: std::collections::BTreeSet<[u8; 4]> = job.sections.iter().map(|section| section.format.color.to_array()).collect();
            assert!(colours.len() > 1, "the keyword, string and comment are coloured differently: {colours:?}");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn narrow_panels_show_one_column() {
        assert!(!split_fits(MIN_SPLIT_WIDTH - 1.0), "each side would be too narrow to read");
        assert!(split_fits(MIN_SPLIT_WIDTH));
        assert!(split_fits(1200.0));
    }

    #[test]
    fn only_new_and_deleted_files_are_one_sided() {
        let line = |text: &str, kind| DiffLine { text: text.to_string(), kind, old_number: None, new_number: None };
        let new_file = DiffContent::new("new".into(), vec![line("+a", DiffLineKind::Addition), line("+b", DiffLineKind::Addition)]);
        let deleted = DiffContent::new("gone".into(), vec![line("-a", DiffLineKind::Deletion)]);
        let grown = DiffContent::new("grown".into(), vec![line(" a", DiffLineKind::Context), line("+b", DiffLineKind::Addition)]);
        let edited = DiffContent::new("edited".into(), vec![line("-a", DiffLineKind::Deletion), line("+b", DiffLineKind::Addition)]);
        assert!(new_file.is_one_sided() && deleted.is_one_sided());
        assert!(!grown.is_one_sided(), "a file that only gained lines still has its old lines on the left");
        assert!(!edited.is_one_sided());
    }

    #[test]
    fn unified_rows_wrap_long_lines_too() {
        let long = format!("+{}", "word ".repeat(120));
        let lines = vec![DiffLine { text: long, kind: DiffLineKind::Addition, old_number: None, new_number: Some(1) }];
        let content = DiffContent::new("new.txt".to_string(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 500.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, false, 0.0);
            assert!(style.wrapped_lines(0) > 1, "a 600-column line wraps in a 700-point view");
            assert!(style.total <= 700.0, "the view fits its width instead of scrolling sideways");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn tabs_count_as_several_columns() {
        assert_eq!(columns("a\tb"), 1 + TAB_COLUMNS + 1);
    }

    #[test]
    fn headers_start_one_column_in_where_code_content_starts() {
        assert_eq!(text_offset(DiffLineKind::Hunk, 8.0), 8.0);
        assert_eq!(text_offset(DiffLineKind::Metadata, 8.0), 8.0);
        for kind in [DiffLineKind::Context, DiffLineKind::Addition, DiffLineKind::Deletion] {
            assert_eq!(text_offset(kind, 8.0), 0.0, "{kind:?} text begins with its marker, so it is not shifted");
        }
    }

    #[test]
    fn wrapped_header_rows_match_their_measured_height() {
        let header = format!("@@ -1,2 +1,2 @@ {}", "fn long_name_part ".repeat(60));
        let lines = vec![
            DiffLine { text: header.clone(), kind: DiffLineKind::Hunk, old_number: None, new_number: None },
            DiffLine { text: format!("+{}", "word ".repeat(60)), kind: DiffLineKind::Addition, old_number: None, new_number: Some(1) },
        ];
        let content = DiffContent::new("header.rs".to_string(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 500.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, false, 0.0);
            assert_eq!(text_offset(DiffLineKind::Hunk, style.char_width), style.char_width);
            let wrapped = style.wrapped_lines(0);
            assert!(wrapped > 1, "a long hunk header wraps in a 700-point view");
            // The drawn header starts one column in, so it wraps onto exactly the rows allowed for.
            let mut job = layout(&header, &style.font, Color32::RED, &[], &[]);
            job.wrap.max_width = wrap_width_of(DiffLineKind::Hunk, style.wrap_width, style.char_width);
            let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
            assert_eq!(galley.rows.len(), wrapped);
            assert_eq!(style.unified_row_height(0), galley.size().y + 2.0, "the row is exactly as tall as the drawn header");
            // The code beside it keeps the full width.
            assert_eq!(style.wrapped_lines(1), {
                let mut job = layout(&content.lines[1].text, &style.font, Color32::RED, &[], &[]);
                job.wrap.max_width = style.wrap_width;
                ui.ctx().fonts_mut(|fonts| fonts.layout_job(job)).rows.len()
            });
        });
        output.textures_delta.clear();
    }
    #[test]
    fn long_file_headers_stay_on_one_line() {
        let path = "Sources/Weather/Features/Forecast/".repeat(4) + "ForecastView.swift";
        let header = format!("diff --git a/{path} b/{path}");
        let lines = vec![DiffLine { text: header.clone(), kind: DiffLineKind::Metadata, old_number: None, new_number: None }];
        let content = DiffContent::new("header.swift".to_string(), lines);
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 500.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let style = Style::new(ui, &content, false, 0.0);
            assert_eq!(style.wrapped_lines(0), 1, "a file header is measured as one row");
            // The drawn header is one row too, cut short with an ellipsis.
            let mut job = layout(&header, &style.font, Color32::RED, &[], &[]);
            wrap_line(&mut job, DiffLineKind::Metadata, style.wrap_width, style.char_width);
            let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
            assert_eq!(galley.rows.len(), 1);
            assert!(galley.elided);
            assert_eq!(galley.rows[0].glyphs.last().map(|glyph| glyph.chr), Some('…'));
            assert_eq!(style.unified_row_height(0), style.row_height, "the header takes one ordinary row");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn long_headers_lose_the_middle_of_their_paths() {
        let header = "diff --git a/App/HourlyView.swift b/App/HourlyView.swift";
        assert_eq!(elide_header(header, header.len()), None, "a header that fits is unchanged");
        let short = elide_header(header, 50).unwrap();
        assert_eq!(short, "diff --git a/App/… b/App/HourlyView.swift");
        assert!(short.chars().count() <= 50);
        assert_eq!(elide_header(header, 30).unwrap(), "diff … b/App/HourlyView.swift");
        assert_eq!(elide_header(header, 24).unwrap(), "diff …HourlyView.swift");
        for columns in 20..header.len() {
            if let Some(elided) = elide_header(header, columns) {
                assert!(elided.chars().count() <= columns, "{elided} in {columns}");
                assert!(elided.ends_with("HourlyView.swift"), "{elided}");
            }
        }
        assert_eq!(elide_header("index 1f0d598..ae14e08 100644", 20), None, "a line without paths has its end cut");
        assert_eq!(elide_header(header, 15), None, "with no boundary leaving room, the end is cut");
    }

    fn meta(text: &str) -> DiffLine {
        DiffLine { text: text.into(), kind: DiffLineKind::Metadata, old_number: None, new_number: None }
    }

    fn code(text: &str, kind: DiffLineKind) -> DiffLine {
        DiffLine { text: text.into(), kind, old_number: Some(1), new_number: Some(1) }
    }

    #[test]
    fn a_single_files_git_headers_take_no_room() {
        let lines = vec![
            meta("diff --git a/notes.txt b/notes.txt"),
            meta("index 66a52ee..0f4a1ac 100644"),
            meta("--- a/notes.txt"),
            meta("+++ b/notes.txt"),
            DiffLine { text: "@@ -1 +1 @@".into(), kind: DiffLineKind::Hunk, old_number: None, new_number: None },
            code("--- not a header", DiffLineKind::Deletion),
            code("+++ not a header", DiffLineKind::Addition),
            meta("\\ No newline at end of file"),
        ];
        let headers = file_headers(&lines);
        assert_eq!(&headers[..4], &[Header::Hidden, Header::Hidden, Header::Hidden, Header::Hidden]);
        assert!(headers[4..].iter().all(|header| *header == Header::Shown), "{headers:?}");
    }

    #[test]
    fn several_files_keep_a_banner_naming_each() {
        let lines = vec![
            meta("diff --git a/a.txt b/a.txt"),
            meta("new file mode 100644"),
            meta("index 0000000..e69de29"),
            meta("--- /dev/null"),
            meta("+++ b/a.txt"),
            DiffLine { text: "@@ -0,0 +1 @@".into(), kind: DiffLineKind::Hunk, old_number: None, new_number: None },
            code("+one", DiffLineKind::Addition),
            meta("diff --git a/old dir/b.txt b/old dir/b.txt"),
            meta("deleted file mode 100644"),
            meta("--- a/old dir/b.txt"),
            meta("+++ /dev/null"),
        ];
        let headers = file_headers(&lines);
        assert_eq!(headers[0], Header::File("a.txt".into()));
        assert_eq!(headers[1], Header::Shown, "a mode change is worth reading");
        assert_eq!(headers[7], Header::File("old dir/b.txt".into()), "a deleted file is named by its old path");
        assert_eq!(headers[8], Header::Shown);
        assert_eq!(&headers[9..], &[Header::Hidden, Header::Hidden]);
        assert_eq!(path_of_diff_line("diff --git a/x y b/x y"), "x y");
    }
}
