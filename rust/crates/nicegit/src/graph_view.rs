use std::collections::{BTreeMap, HashMap, HashSet};

use egui::epaint::{CubicBezierShape, PathStroke};
use egui::{Color32, FontId, Painter, Pos2, Rect, Stroke};
use egui_phosphor::regular::ARCHIVE_BOX;
use nicegit_core::graph::{GraphRow, GraphSegment};
use nicegit_core::Stash;

use crate::i18n::{tr, tr_fmt};
use crate::theme::graph_color as color;

pub const LANE_WIDTH: f32 = 20.0;
const LEFT_PADDING: f32 = 8.0;
pub const NODE_RADIUS: f32 = 11.0;

/// How a row's node is drawn.
pub enum Node<'a> {
    /// A commit, with its author's initials.
    Commit { initials: &'a str, merge: bool },
    /// Uncommitted work: a dashed ring.
    WorkingTree,
    /// A stash: a node the size of a commit's, filled with `fill` and holding an archive icon.
    Stash { fill: Color32 },
}

/// One row of the history list: a row of the layout, or a stash drawn above its base commit.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// A row of the layout, by its index.
    Commit(usize),
    Stash(StashRow),
}

/// A stash's own row in the graph.
#[derive(Clone, Debug, PartialEq)]
pub struct StashRow {
    /// The stash's index in the snapshot's stashes.
    pub stash: usize,
    /// The lane of the stash's node: the first lane right of the base commit's lane that no line
    /// passes through this row. Other lanes never move for it.
    pub lane: usize,
    /// The lane the dashed line from the node reaches at the row's bottom edge: the next stash's
    /// node when another stash shares the base, otherwise the base commit's lane.
    pub toward: usize,
    /// The colour of the base commit's lane.
    pub color: usize,
    /// The lines that continue through this row, one per lane, drawn straight down.
    pub passing: Vec<GraphSegment>,
}

pub fn width_for(lane_count: usize) -> f32 {
    LEFT_PADDING * 2.0 + LANE_WIDTH * lane_count.saturating_sub(1) as f32 + NODE_RADIUS * 2.0
}

pub fn lane_x(rect: Rect, lane: usize) -> f32 {
    rect.left() + LEFT_PADDING + NODE_RADIUS + lane as f32 * LANE_WIDTH
}

/// How far right of its lane a stash's tile sits: half a lane, so the line from the tile has room
/// to curve into its base commit instead of squeezing between two nodes.
pub const STASH_SHIFT: f32 = LANE_WIDTH / 2.0;

/// The centre x of a stash tile in `lane`.
pub fn stash_x(rect: Rect, lane: usize) -> f32 {
    lane_x(rect, lane) + STASH_SHIFT
}

/// Lines the history list in order, with each stash drawn as a row directly above its base
/// commit's row. A stash whose base is not among `rows` is left out. Stashes sharing a base keep
/// the order given, so stash@{0} comes first.
///
/// `hash_at` names the commit of each row, or gives `None` for the working tree row. The rows
/// themselves are not changed, so the lanes of the commits stay where the layout put them.
pub fn with_stashes<'a>(rows: &[GraphRow], hash_at: impl Fn(usize) -> Option<&'a str>, stashes: &[Stash]) -> Vec<Entry> {
    // Without stashes, which is the default, the rows are listed as they are.
    if stashes.is_empty() {
        return (0..rows.len()).map(Entry::Commit).collect();
    }
    let mut row_of: HashMap<&str, usize> = HashMap::with_capacity(rows.len());
    for index in 0..rows.len() {
        if let Some(hash) = hash_at(index) {
            row_of.entry(hash).or_insert(index);
        }
    }
    let mut above: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, stash) in stashes.iter().enumerate() {
        if let Some(&row) = stash.base.as_deref().and_then(|base| row_of.get(base)) {
            above.entry(row).or_default().push(index);
        }
    }
    let mut entries = Vec::with_capacity(rows.len() + stashes.len());
    for row in 0..rows.len() {
        if let Some(group) = above.get(&row) {
            let passing = crossing_lines(rows, row);
            let taken: HashSet<usize> = passing.iter().map(|segment| segment.to_lane).collect();
            let lane = (rows[row].lane + 1..).find(|lane| !taken.contains(lane)).unwrap_or(rows[row].lane + 1);
            for (position, &stash) in group.iter().enumerate() {
                let toward = if position + 1 < group.len() { lane } else { rows[row].lane };
                entries.push(Entry::Stash(StashRow { stash, lane, toward, color: rows[row].color, passing: passing.clone() }));
            }
        }
        entries.push(Entry::Commit(row));
    }
    entries
}

/// The lines that cross from the row above `row` into it, one per lane, as straight segments.
/// They are the lines leaving the row above at its bottom edge.
fn crossing_lines(rows: &[GraphRow], row: usize) -> Vec<GraphSegment> {
    let Some(above) = row.checked_sub(1).and_then(|index| rows.get(index)) else { return Vec::new() };
    let mut lanes: BTreeMap<usize, GraphSegment> = BTreeMap::new();
    for segment in above.segments.iter().filter(|segment| !segment.ends_at_node) {
        lanes.entry(segment.to_lane).or_insert(GraphSegment {
            from_lane: segment.to_lane,
            to_lane: segment.to_lane,
            starts_at_node: false,
            ends_at_node: false,
            color: segment.color,
            line: segment.line,
            from_line: segment.line,
        });
    }
    lanes.into_values().collect()
}

/// The lane count the stash nodes need, or zero when no stash row is drawn. The graph is widened
/// to this when it is larger than the commits need.
pub fn stash_lanes(entries: &[Entry]) -> usize {
    entries
        .iter()
        .filter_map(|entry| match entry {
            // A stash's tile sits half a lane right of its lane, so count one lane more.
            Entry::Stash(row) => Some(row.lane + 2),
            Entry::Commit(_) => None,
        })
        .max()
        .unwrap_or(0)
}

/// Paints a stash's row: the lines passing through it, a dashed line in `fill` from its node down
/// to the next stash or into its base commit's node in the row below, and the node itself, filled
/// with `fill`. `painter` must reach half a row below `rect` for the line to the base.
pub fn paint_stash_row(painter: &Painter, rect: Rect, row: &StashRow, background: Color32, fill: Color32) {
    let (x, y) = (stash_x(rect, row.lane), rect.center().y);
    // The lines passing through the row stay in their lanes.
    paint_segments(painter, rect, &row.passing);
    // The same weight as the graph's other lines, so the stash reads as one of them.
    let stroke = Stroke::new(2.0, fill);
    if row.toward == row.lane {
        // Straight down to the next stash on the same base, which sits in the same place.
        dashed_path(painter, &[Pos2::new(x, y), Pos2::new(x, rect.bottom())], stroke);
    } else {
        // Down out of the stash and round in a smooth elbow into the side of the base commit's
        // node in the row below, the way a branch line joins its parent. `painter` must reach
        // that far; the base's node is drawn over the end.
        let to = Pos2::new(lane_x(rect, row.toward), rect.bottom() + rect.height() / 2.0);
        let curve = [Pos2::new(x, y), Pos2::new(x, y + (to.y - y) * 0.85), Pos2::new(x + (to.x - x) * 0.4, to.y), to];
        dashed_path(painter, &bezier_points(curve, 48), stroke);
    }
    paint_node(painter, Pos2::new(x, y), Node::Stash { fill }, color(row.color), background);
}

/// The message a stash shows in the history. Git's own wording for a stash saved without a
/// message, "WIP on <branch>: <hash> <subject>", becomes "WIP on <branch>", and
/// "On <branch>: <text>", as saved with a message, shows just the text. Anything else is kept.
pub fn stash_display_message(message: &str) -> String {
    let message = message.trim();
    if message.is_empty() {
        return tr("Stashed changes").to_string();
    }
    if let Some(rest) = message.strip_prefix("WIP on ") {
        let Some((branch, _)) = rest.split_once(": ") else { return message.to_string() };
        return if branch == "(no branch)" { tr("Stashed changes").to_string() } else { tr_fmt!("WIP on {branch}", branch = branch) };
    }
    if let Some(rest) = message.strip_prefix("On ") {
        let Some((_, text)) = rest.split_once(": ") else { return message.to_string() };
        let text = text.trim();
        return if text.is_empty() { tr("Stashed changes").to_string() } else { text.to_string() };
    }
    message.to_string()
}

/// The name of the branch a stash saved with a message was made on, from Git's "On <branch>: <text>".
/// `None` for any other message, including Git's "WIP on" wording, whose shown text names the
/// branch already.
pub fn stash_branch(message: &str) -> Option<&str> {
    let (branch, text) = message.trim().strip_prefix("On ")?.split_once(": ")?;
    (!branch.is_empty() && branch != "(no branch)" && !text.trim().is_empty()).then_some(branch)
}

/// `count + 1` points along the cubic Bézier curve with control points `curve`.
fn bezier_points(curve: [Pos2; 4], count: usize) -> Vec<Pos2> {
    (0..=count)
        .map(|i| {
            let t = i as f32 / count as f32;
            let u = 1.0 - t;
            let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            let mut point = egui::Vec2::ZERO;
            for (weight, control) in weights.iter().zip(curve) {
                point += control.to_vec2() * *weight;
            }
            point.to_pos2()
        })
        .collect()
}

/// A path through `points` drawn as short rounded dashes, carried evenly across its corners.
fn dashed_path(painter: &Painter, points: &[Pos2], stroke: Stroke) {
    const DASH: f32 = 5.0;
    const GAP: f32 = 3.5;
    // How far into the current dash (positive) or gap (negative) the pattern is.
    let mut phase = DASH;
    let mut dash: Vec<Pos2> = Vec::new();
    for pair in points.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let length = (end - start).length();
        if length <= 0.0 {
            continue;
        }
        let direction = (end - start) / length;
        let mut along = 0.0;
        while along < length {
            if phase > 0.0 {
                if dash.is_empty() {
                    dash.push(start + direction * along);
                }
                let step = phase.min(length - along);
                along += step;
                phase -= step;
                dash.push(start + direction * along);
                if phase <= 0.0 {
                    painter.add(egui::Shape::line(std::mem::take(&mut dash), stroke));
                    phase = -GAP;
                }
            } else {
                let step = (-phase).min(length - along);
                along += step;
                phase += step;
                if phase >= 0.0 {
                    phase = DASH;
                }
            }
        }
    }
    if dash.len() > 1 {
        painter.add(egui::Shape::line(dash, stroke));
    }
}

/// A ring of short arcs around `center`.
fn dashed_ring(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    let dashes = 12;
    for i in 0..dashes {
        let a0 = i as f32 / dashes as f32 * std::f32::consts::TAU;
        let a1 = a0 + std::f32::consts::TAU / dashes as f32 * 0.55;
        let p0 = center + egui::vec2(a0.cos(), a0.sin()) * radius;
        let p1 = center + egui::vec2(a1.cos(), a1.sin()) * radius;
        painter.line_segment([p0, p1], stroke);
    }
}

/// Initials for an author name, such as "AP" for "Ada Park".
pub fn initials(name: &str) -> String {
    let mut letters = name.split_whitespace().filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    let first = letters.next();
    let last = letters.next_back();
    [first, last].into_iter().flatten().flat_map(char::to_uppercase).collect()
}

/// Paints one row: lines entering from the row above, lines leaving towards the row below,
/// and the node.
pub fn paint_row(painter: &Painter, rect: Rect, row: &GraphRow, node: Node, background: Color32) {
    paint_segments(painter, rect, &row.segments);
    let center = Pos2::new(lane_x(rect, row.lane), rect.center().y);
    paint_node(painter, center, node, color(row.color), background);
}

/// Paints the lines of one row: those entering from the row above and those leaving below.
fn paint_segments(painter: &Painter, rect: Rect, segments: &[GraphSegment]) {
    let (top, middle, bottom) = (rect.top(), rect.center().y, rect.bottom());
    for segment in segments {
        let start = Pos2::new(lane_x(rect, segment.from_lane), if segment.starts_at_node { middle } else { top });
        let end = Pos2::new(lane_x(rect, segment.to_lane), if segment.ends_at_node { middle } else { bottom });
        let stroke = Stroke::new(2.0, color(segment.color));
        if segment.from_lane == segment.to_lane {
            painter.line_segment([start, end], stroke);
        } else {
            // Bend with vertical tangents, so lines leave and enter lanes smoothly.
            let bend = (end.y - start.y) / 2.0;
            let points = [start, Pos2::new(start.x, start.y + bend), Pos2::new(end.x, end.y - bend), end];
            painter.add(CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, PathStroke::from(stroke)));
        }
    }
}

/// Paints a row's node centred on `center`.
fn paint_node(painter: &Painter, center: Pos2, node: Node, node_color: Color32, background: Color32) {
    match node {
        Node::WorkingTree => {
            painter.circle_filled(center, NODE_RADIUS, background);
            dashed_ring(painter, center, NODE_RADIUS - 1.0, Stroke::new(2.0, node_color));
        }
        Node::Stash { fill } => {
            // A rounded square, not a circle, so a stash never reads as a commit, in a soft halo
            // of its own colour.
            let tile = Rect::from_center_size(center, egui::vec2(NODE_RADIUS * 2.0 - 2.0, NODE_RADIUS * 2.0 - 2.0));
            painter.rect_filled(tile.expand(3.5), 9.0, fill.gamma_multiply(0.3));
            painter.rect_filled(tile.expand(1.5), 7.5, background);
            painter.rect_filled(tile, 6.0, fill);
            // A lighter top edge gives the tile a little depth.
            painter.rect_filled(
                Rect::from_min_max(tile.left_top(), Pos2::new(tile.right(), tile.center().y)).shrink2(egui::vec2(3.0, 2.0)),
                3.0,
                Color32::WHITE.gamma_multiply(0.12),
            );
            painter.text(
                center + egui::vec2(0.0, 0.5),
                egui::Align2::CENTER_CENTER,
                ARCHIVE_BOX,
                FontId::proportional(13.0),
                Color32::WHITE,
            );
        }
        Node::Commit { merge: true, .. } => {
            painter.circle(center, 4.5, node_color, Stroke::new(2.0, background));
        }
        Node::Commit { initials, .. } => {
            painter.circle(center, NODE_RADIUS, node_color, Stroke::new(2.0, background));
            painter.text(center, egui::Align2::CENTER_CENTER, initials, crate::theme::strong(9.5), Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use nicegit_core::graph::layout;
    use nicegit_core::Commit;

    use super::*;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            short_hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            refs: vec![],
            subject: hash.into(),
            author_name: String::new(),
            author_email: String::new(),
            relative_date: String::new(),
            commit_time: None,
        }
    }

    /// Stash `index`, made on `base`, as Git lists it: stash@{index}.
    fn stash(index: usize, base: Option<&str>) -> Stash {
        Stash {
            hash: format!("stash-{index}"),
            reference: format!("stash@{{{index}}}"),
            message: format!("Work {index}"),
            base: base.map(str::to_string),
        }
    }

    /// Lays out `commits` and lists them with `stashes`, the way the history does.
    fn list(commits: &[Commit], pinned: &str, stashes: &[Stash]) -> (Vec<GraphRow>, Vec<Entry>) {
        let rows = layout(commits, Some(pinned), 8);
        let entries = with_stashes(&rows, |index| commits.get(index).map(|c| c.hash.as_str()), stashes);
        (rows, entries)
    }

    #[test]
    fn a_stash_is_listed_directly_above_its_base_commit() {
        let commits = [commit("c2", &["c1"]), commit("c1", &["c0"]), commit("c0", &[])];
        let (rows, entries) = list(&commits, "c2", &[stash(0, Some("c1"))]);
        let [Entry::Commit(0), Entry::Stash(row), Entry::Commit(1), Entry::Commit(2)] = entries.as_slice() else {
            panic!("stash above its base, got {entries:?}");
        };
        assert_eq!(row.stash, 0);
        assert_eq!(row.toward, rows[1].lane, "the dashed line leads to the base's lane");
        assert_eq!(row.color, rows[1].color, "the stash takes its base's colour");
        assert!(row.lane > rows[1].lane, "the node sits beside the base's lane");
    }

    #[test]
    fn stashes_sharing_a_base_are_listed_newest_first_and_chained() {
        let commits = [commit("c2", &["c1"]), commit("c1", &["c0"]), commit("c0", &[])];
        let (rows, entries) = list(&commits, "c2", &[stash(0, Some("c1")), stash(1, Some("c1"))]);
        let [Entry::Commit(0), Entry::Stash(first), Entry::Stash(second), Entry::Commit(1), Entry::Commit(2)] = entries.as_slice() else {
            panic!("two stashes above one base, got {entries:?}");
        };
        assert_eq!((first.stash, second.stash), (0, 1), "stash@{{0}} is the upper row");
        assert_eq!(first.lane, second.lane, "stashes on one base share a lane");
        assert_eq!(first.toward, first.lane, "the upper node leads down to the lower one");
        assert_eq!(second.toward, rows[1].lane, "the lower node leads to the base");
    }

    #[test]
    fn a_stash_whose_base_is_not_loaded_is_not_listed() {
        let commits = [commit("c2", &["c1"]), commit("c1", &[])];
        let (_, entries) = list(&commits, "c2", &[stash(0, Some("elsewhere")), stash(1, None)]);
        assert_eq!(entries, vec![Entry::Commit(0), Entry::Commit(1)]);
        let (_, none) = list(&commits, "c2", &[]);
        assert_eq!(none, vec![Entry::Commit(0), Entry::Commit(1)]);
    }

    #[test]
    fn a_stash_passes_the_lanes_it_crosses_and_takes_a_free_lane_beside_its_base() {
        // m merges f into b; f and b both branch from a. Lane 0 is the checkout's line.
        let commits = [commit("m", &["b", "f"]), commit("f", &["a"]), commit("b", &["a"]), commit("a", &[])];
        let before = layout(&commits, Some("m"), 8);
        let (rows, entries) = list(&commits, "m", &[stash(0, Some("b"))]);
        assert_eq!(rows, before, "listing the stash leaves the commit rows as they were");
        let row = entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Stash(row) => Some(row),
                Entry::Commit(_) => None,
            })
            .expect("the stash is listed");
        let crossing: Vec<usize> = row.passing.iter().map(|segment| segment.to_lane).collect();
        assert_eq!(crossing, vec![0, 1], "the lines into b and f pass straight through");
        assert!(row.passing.iter().all(|segment| !segment.starts_at_node && !segment.ends_at_node && segment.from_lane == segment.to_lane));
        assert_eq!(row.lane, 2, "the node skips the lanes the passing lines hold");
        assert_eq!(row.toward, rows[2].lane);
    }

    #[test]
    fn stash_lanes_counts_the_lanes_its_nodes_need() {
        let commits = [commit("c1", &["c0"]), commit("c0", &[])];
        let (_, none) = list(&commits, "c1", &[]);
        assert_eq!(stash_lanes(&none), 0);
        let (_, one) = list(&commits, "c1", &[stash(0, Some("c0"))]);
        assert_eq!(stash_lanes(&one), 3, "a stash beside lane 0 sits half a lane past lane 1");
    }

    #[test]
    fn initials_use_first_and_last_words() {
        assert_eq!(initials("Ada Park"), "AP");
        assert_eq!(initials("lee van chen"), "LC");
        assert_eq!(initials("Prince"), "P");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn a_stash_saved_without_a_message_names_its_branch() {
        assert_eq!(stash_display_message("WIP on main: 14dcf1e Add a second line"), "WIP on main");
        assert_eq!(stash_display_message("WIP on feature/a: b2c3d4e Fix: the thing"), "WIP on feature/a");
    }

    #[test]
    fn a_stash_saved_with_a_message_shows_that_message() {
        assert_eq!(stash_display_message("On main: Try another layout"), "Try another layout");
        assert_eq!(
            stash_display_message("On my: branch: keep: colons"),
            "branch: keep: colons",
            "the text starts after the first separator"
        );
    }

    #[test]
    fn a_stash_on_a_detached_head_without_a_message_is_plainly_named() {
        assert_eq!(stash_display_message("WIP on (no branch): 14dcf1e Add a second line"), "Stashed changes");
    }

    #[test]
    fn an_empty_message_is_plainly_named() {
        assert_eq!(stash_display_message(""), "Stashed changes");
        assert_eq!(stash_display_message("  \n "), "Stashed changes");
    }

    #[test]
    fn a_named_stash_reports_its_branch() {
        assert_eq!(stash_branch("On feature/x: Try another layout"), Some("feature/x"));
        assert_eq!(stash_branch("WIP on main: 1234567 Add notes"), None, "the shown text names the branch already");
        assert_eq!(stash_branch("On (no branch): idea"), None);
        assert_eq!(stash_branch("On main: "), None);
        assert_eq!(stash_branch("Something else"), None);
    }

    #[test]
    fn any_other_message_is_kept_as_it_is() {
        assert_eq!(stash_display_message("Half-finished parser"), "Half-finished parser");
        assert_eq!(stash_display_message("WIP on main"), "WIP on main", "no separator, so no hash to read");
        assert_eq!(stash_display_message("On main"), "On main");
    }
}
