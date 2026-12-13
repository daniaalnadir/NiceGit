//! Colours, fonts, and spacing. Every view takes its colours from here so light and dark
//! appearances and the graph palettes stay consistent.

use std::sync::atomic::{AtomicU8, Ordering};

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GraphPalette {
    #[default]
    Standard,
    /// Okabe–Ito colours, distinguishable with the common forms of colour blindness.
    ColorBlindSafe,
    Muted,
    /// Soft pastel lanes, for a graph that sits well beside a pastel colour theme.
    Pastel,
}

impl GraphPalette {
    pub fn title(self) -> &'static str {
        match self {
            GraphPalette::Standard => crate::i18n::tr("Standard"),
            GraphPalette::ColorBlindSafe => crate::i18n::tr("Colour-blind safe"),
            GraphPalette::Muted => crate::i18n::tr("Muted"),
            GraphPalette::Pastel => crate::i18n::tr("Pastel"),
        }
    }

    fn colors(self) -> &'static [Color32; 8] {
        match self {
            GraphPalette::Standard => &STANDARD,
            GraphPalette::ColorBlindSafe => &COLOR_BLIND_SAFE,
            GraphPalette::Muted => &MUTED,
            GraphPalette::Pastel => &PASTEL,
        }
    }
}

/// The colour theme: Classic, or a pastel tint of the window, panels, and accent colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ColorTheme {
    #[default]
    Classic,
    Blossom,
    Mint,
    Lavender,
    Peach,
    Sky,
}

impl ColorTheme {
    pub const ALL: [ColorTheme; 6] =
        [ColorTheme::Classic, ColorTheme::Blossom, ColorTheme::Mint, ColorTheme::Lavender, ColorTheme::Peach, ColorTheme::Sky];

    pub fn title(self) -> &'static str {
        match self {
            ColorTheme::Classic => crate::i18n::tr("Classic"),
            ColorTheme::Blossom => crate::i18n::tr("Blossom"),
            ColorTheme::Mint => crate::i18n::tr("Mint"),
            ColorTheme::Lavender => crate::i18n::tr("Lavender"),
            ColorTheme::Peach => crate::i18n::tr("Peach"),
            ColorTheme::Sky => crate::i18n::tr("Sky"),
        }
    }

    /// The hue Sprig takes, in degrees. Classic is `None`: Sprig keeps its own greens.
    pub fn sprig_hue(self) -> Option<f32> {
        match self {
            ColorTheme::Classic => None,
            ColorTheme::Blossom => Some(335.0),
            ColorTheme::Mint => Some(165.0),
            ColorTheme::Lavender => Some(262.0),
            ColorTheme::Peach => Some(22.0),
            ColorTheme::Sky => Some(205.0),
        }
    }
}

static COLOR_THEME: AtomicU8 = AtomicU8::new(0);
/// The theme used in dark appearance, which is the same as `COLOR_THEME` unless the person chose
/// a different one for dark mode.
static DARK_COLOR_THEME: AtomicU8 = AtomicU8::new(0);
/// Whether the window is showing its dark appearance, noted each frame.
static SHOWING_DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets the theme shown in light appearance and the one shown in dark appearance.
pub fn set_color_themes(light: ColorTheme, dark: ColorTheme) {
    COLOR_THEME.store(light as u8, Ordering::Relaxed);
    DARK_COLOR_THEME.store(dark as u8, Ordering::Relaxed);
}

/// Notes which appearance the window is showing, so code without a `Ui` picks the right theme.
pub fn note_showing_dark(dark: bool) {
    SHOWING_DARK.store(dark, Ordering::Relaxed);
}

/// The theme of the appearance the window is showing.
pub fn color_theme() -> ColorTheme {
    color_theme_for(SHOWING_DARK.load(Ordering::Relaxed))
}

/// The theme shown in light (`dark` false) or dark appearance.
pub fn color_theme_for(dark: bool) -> ColorTheme {
    let stored = if dark { &DARK_COLOR_THEME } else { &COLOR_THEME };
    ColorTheme::ALL.get(stored.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
}

const STANDARD: [Color32; 8] = [
    Color32::from_rgb(0x3f, 0xc1, 0x7f),
    Color32::from_rgb(0x4c, 0x8d, 0xf6),
    Color32::from_rgb(0xf0, 0x8c, 0x2e),
    Color32::from_rgb(0xb3, 0x6b, 0xe8),
    Color32::from_rgb(0xef, 0x55, 0x6f),
    Color32::from_rgb(0x22, 0xb8, 0xc8),
    Color32::from_rgb(0xd9, 0xb1, 0x2a),
    Color32::from_rgb(0x8f, 0x99, 0xad),
];

const COLOR_BLIND_SAFE: [Color32; 8] = [
    Color32::from_rgb(0x00, 0x9e, 0x73),
    Color32::from_rgb(0x00, 0x72, 0xb2),
    Color32::from_rgb(0xe6, 0x9f, 0x00),
    Color32::from_rgb(0xcc, 0x79, 0xa7),
    Color32::from_rgb(0xd5, 0x5e, 0x00),
    Color32::from_rgb(0x56, 0xb4, 0xe9),
    Color32::from_rgb(0xf0, 0xe4, 0x42),
    Color32::from_rgb(0x99, 0x99, 0x99),
];

const MUTED: [Color32; 8] = [
    Color32::from_rgb(0x6f, 0xa8, 0x8c),
    Color32::from_rgb(0x74, 0x92, 0xbd),
    Color32::from_rgb(0xc4, 0x93, 0x6b),
    Color32::from_rgb(0x9d, 0x83, 0xb8),
    Color32::from_rgb(0xbe, 0x7a, 0x85),
    Color32::from_rgb(0x6c, 0xa6, 0xad),
    Color32::from_rgb(0xb4, 0xa4, 0x6a),
    Color32::from_rgb(0x8c, 0x92, 0x9c),
];

/// Candy pastels: light enough to stay soft, saturated enough to hold a line on any backdrop.
const PASTEL: [Color32; 8] = [
    Color32::from_rgb(0xf5, 0x89, 0xb7),
    Color32::from_rgb(0x4f, 0xcc, 0x92),
    Color32::from_rgb(0xb5, 0x9f, 0xff),
    Color32::from_rgb(0xf4, 0x97, 0x52),
    Color32::from_rgb(0x49, 0xbd, 0xff),
    Color32::from_rgb(0xcd, 0xaf, 0x33),
    Color32::from_rgb(0x00, 0xcc, 0xcc),
    Color32::from_rgb(0xd6, 0x93, 0xea),
];

static PALETTE: AtomicU8 = AtomicU8::new(0);

pub fn set_graph_palette(palette: GraphPalette) {
    PALETTE.store(palette as u8, Ordering::Relaxed);
}

pub fn graph_palette() -> GraphPalette {
    match PALETTE.load(Ordering::Relaxed) {
        1 => GraphPalette::ColorBlindSafe,
        2 => GraphPalette::Muted,
        3 => GraphPalette::Pastel,
        _ => GraphPalette::Standard,
    }
}

/// The colour of graph line `index` in the chosen palette.
pub fn graph_color(index: usize) -> Color32 {
    let palette = graph_palette();
    let colors = palette.colors();
    // The pastel lanes are in the colour themes' order, so a pastel theme's first line takes
    // its own hue.
    let offset = match (palette, color_theme()) {
        (GraphPalette::Pastel, theme) if theme != ColorTheme::Classic => theme as usize - 1,
        _ => 0,
    };
    colors[(index + offset) % colors.len()]
}

pub const GRAPH_COLOR_COUNT: usize = 8;

/// Semantic colours for the current appearance.
#[derive(Clone, Copy)]
pub struct Colors {
    pub accent: Color32,
    pub accent_text: Color32,
    pub added: Color32,
    pub removed: Color32,
    pub modified: Color32,
    pub renamed: Color32,
    pub conflict: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub muted: Color32,
    pub subtle_bg: Color32,
    pub card_bg: Color32,
    pub border: Color32,
    pub added_bg: Color32,
    pub removed_bg: Color32,
    pub added_word_bg: Color32,
    pub removed_word_bg: Color32,
    pub banner_bg: Color32,
    pub tag: Color32,
    pub local_branch: Color32,
    pub remote_branch: Color32,
    /// The fill of a stash's graph node and its refs pill. The same in every colour theme.
    pub stash: Color32,
}

/// Semantic colours for the current colour theme and appearance.
pub fn colors(dark: bool) -> Colors {
    colors_for(color_theme_for(dark), dark)
}

/// Semantic colours for `theme` in light or dark. Classic is the original palette; the pastel
/// themes keep its status colours, which already pass contrast, and change the accent and the
/// backgrounds that sit behind text.
pub fn colors_for(theme: ColorTheme, dark: bool) -> Colors {
    let mut c = classic_colors(dark);
    if let Some(tint) = tint(theme, dark) {
        c.accent = tint.accent;
        c.accent_text = tint.accent_text;
        c.muted = tint.muted;
        c.subtle_bg = tint.subtle_bg;
        c.card_bg = tint.card_bg;
        c.border = tint.border;
    }
    // Branch pills carry white text, so both appearances use the light theme's deep accent.
    if let Some(light) = tint(theme, false) {
        c.local_branch = light.accent;
    }
    c
}

/// The colours a pastel theme sets for one appearance. Classic has none.
struct Tint {
    accent: Color32,
    accent_text: Color32,
    muted: Color32,
    subtle_bg: Color32,
    card_bg: Color32,
    border: Color32,
}

/// The two hues, in OKLCH degrees, a pastel theme is built from: the main hue tints every
/// surface and the accent, and the second sweeps across the window's backdrop beside it.
fn hues(theme: ColorTheme) -> Option<(f32, f32)> {
    match theme {
        ColorTheme::Classic => None,
        ColorTheme::Blossom => Some((354.0, 318.0)),
        ColorTheme::Mint => Some((165.0, 205.0)),
        ColorTheme::Lavender => Some((293.0, 255.0)),
        ColorTheme::Peach => Some((52.0, 18.0)),
        ColorTheme::Sky => Some((238.0, 195.0)),
    }
}

fn tint(theme: ColorTheme, dark: bool) -> Option<Tint> {
    let (h, _) = hues(theme)?;
    Some(if dark {
        Tint {
            // A vivid pastel accent, with deep text on it.
            accent: oklch(0.80, 0.135, h),
            accent_text: oklch(0.22, 0.05, h),
            muted: oklch(0.74, 0.05, h),
            subtle_bg: oklch(0.235, 0.032, h),
            card_bg: oklch(0.25, 0.035, h),
            border: oklch(0.32, 0.045, h),
        }
    } else {
        Tint {
            // A deep, saturated tone of the hue, so it reads as text on the coloured backdrop.
            accent: oklch(0.44, 0.15, h),
            accent_text: Color32::WHITE,
            muted: oklch(0.45, 0.06, h),
            subtle_bg: oklch(0.965, 0.022, h),
            card_bg: Color32::WHITE,
            border: oklch(0.885, 0.042, h),
        }
    })
}

/// A colour from OKLCH lightness (0 to 1), chroma, and hue in degrees, clamped into sRGB.
pub fn oklch(l: f32, c: f32, hue: f32) -> Color32 {
    let (a, b) = (c * hue.to_radians().cos(), c * hue.to_radians().sin());
    let l_ = (l + 0.396_337_8 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_35 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let linear = [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
        -0.004_196_086 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ];
    let encode = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(encode(linear[0]), encode(linear[1]), encode(linear[2]))
}

/// A colour from its `0xRRGGBB` value.
fn hex(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// The backgrounds, text, and widget fills of the interface, for one colour theme and appearance.
struct Surface {
    window: Color32,
    panel: Color32,
    /// The window backdrop's corners, top left, top right, bottom left, and bottom right: the
    /// chrome the sidebars sit on and the cards float over.
    backdrop: [Color32; 4],
    extreme: Color32,
    faint: Color32,
    text: Color32,
    selection: Color32,
    widget_inactive: Color32,
    widget_hovered: Color32,
    widget_active: Color32,
    text_edit_bg: Color32,
    window_stroke: Color32,
    weak_text: Color32,
}

fn surface(theme: ColorTheme, dark: bool) -> Surface {
    let Some((h, h2)) = hues(theme) else {
        return classic_surface(dark);
    };
    if dark {
        Surface {
            window: oklch(0.205, 0.028, h),
            panel: oklch(0.245, 0.06, h),
            backdrop: [oklch(0.285, 0.075, h), oklch(0.255, 0.07, h2), oklch(0.215, 0.05, h), oklch(0.235, 0.06, h2)],
            extreme: oklch(0.17, 0.022, h),
            faint: oklch(0.235, 0.032, h),
            text: oklch(0.95, 0.018, h),
            selection: oklch(0.38, 0.095, h),
            widget_inactive: oklch(0.27, 0.04, h),
            widget_hovered: oklch(0.32, 0.05, h),
            widget_active: oklch(0.37, 0.06, h),
            text_edit_bg: oklch(0.17, 0.022, h),
            window_stroke: oklch(0.42, 0.06, h),
            weak_text: oklch(0.80, 0.04, h),
        }
    } else {
        Surface {
            window: oklch(0.995, 0.006, h),
            panel: oklch(0.895, 0.07, h),
            backdrop: [oklch(0.885, 0.078, h), oklch(0.905, 0.07, h2), oklch(0.915, 0.055, h2), oklch(0.875, 0.08, h)],
            extreme: Color32::WHITE,
            faint: oklch(0.97, 0.018, h),
            text: oklch(0.24, 0.045, h),
            selection: oklch(0.86, 0.095, h),
            widget_inactive: oklch(0.955, 0.028, h),
            widget_hovered: oklch(0.925, 0.045, h),
            widget_active: oklch(0.895, 0.06, h),
            text_edit_bg: oklch(0.99, 0.008, h),
            window_stroke: oklch(0.86, 0.05, h),
            weak_text: oklch(0.42, 0.055, h),
        }
    }
}

fn classic_surface(dark: bool) -> Surface {
    // Each row is window, panel, extreme, faint, text, selection, inactive, hovered, active,
    // text edit, window stroke, and weak text, as `0xRRGGBB` values.
    let v: [u32; 12] = if dark {
        [0x1a1d24, 0x131519, 0x101217, 0x1e222a, 0xe4e7ee, 0x1f4f3a, 0x252a34, 0x2e3440, 0x363d4b, 0x12141a, 0x4a5260, 0xa3abbb]
    } else {
        [0xffffff, 0xf2f3f6, 0xffffff, 0xf1f3f6, 0x1f232b, 0xcfefdc, 0xeceef2, 0xe2e6ec, 0xd8dde5, 0xfbfcfd, 0xdce0e6, 0x4a505c]
    };
    Surface {
        window: hex(v[0]),
        panel: hex(v[1]),
        // A faint wash from green, Classic's accent, to slate, so the cards still lift off it.
        backdrop: if dark {
            [oklch(0.215, 0.016, 165.0), oklch(0.205, 0.018, 255.0), oklch(0.185, 0.012, 255.0), oklch(0.2, 0.014, 165.0)]
        } else {
            [oklch(0.968, 0.012, 165.0), oklch(0.966, 0.01, 255.0), oklch(0.972, 0.008, 255.0), oklch(0.965, 0.013, 165.0)]
        },
        extreme: hex(v[2]),
        faint: hex(v[3]),
        text: hex(v[4]),
        selection: hex(v[5]),
        widget_inactive: hex(v[6]),
        widget_hovered: hex(v[7]),
        widget_active: hex(v[8]),
        text_edit_bg: hex(v[9]),
        window_stroke: hex(v[10]),
        weak_text: hex(v[11]),
    }
}

/// The colours a theme's preview tile in Settings draws with.
pub struct Preview {
    pub window: Color32,
    pub text: Color32,
    pub accent: Color32,
    pub border: Color32,
    pub selection: Color32,
}

pub fn preview(theme: ColorTheme, dark: bool) -> Preview {
    let s = surface(theme, dark);
    let c = colors_for(theme, dark);
    Preview { window: s.window, text: s.text, accent: c.accent, border: c.border, selection: s.selection }
}

/// Paints the window's backdrop over `rect`: a soft gradient between the colour theme's hues, or
/// Classic's plain panel colour. The sidebars sit straight on it and the cards float above it.
pub fn paint_backdrop(painter: &egui::Painter, rect: egui::Rect, dark: bool) {
    paint_backdrop_of(painter, rect, color_theme_for(dark), dark);
}

/// Paints `theme`'s backdrop over `rect`, for the window or a theme's preview tile.
pub fn paint_backdrop_of(painter: &egui::Painter, rect: egui::Rect, theme: ColorTheme, dark: bool) {
    let [tl, tr, bl, br] = surface(theme, dark).backdrop;
    if tl == tr && tl == bl && tl == br {
        painter.rect_filled(rect, 0.0, tl);
        return;
    }
    let (columns, rows) = (12u32, 8u32);
    let mut mesh = egui::Mesh::default();
    let mix = |a: Color32, b: Color32, t: f32| egui::Rgba::from(a) * (1.0 - t) + egui::Rgba::from(b) * t;
    for row in 0..=rows {
        let v = row as f32 / rows as f32;
        for column in 0..=columns {
            let u = column as f32 / columns as f32;
            // Smoothstep both ways, so the hues meet in a soft wash rather than a straight ramp.
            let (su, sv) = (u * u * (3.0 - 2.0 * u), v * v * (3.0 - 2.0 * v));
            let top = mix(tl, tr, su);
            let bottom = mix(bl, br, su);
            let color = top * (1.0 - sv) + bottom * sv;
            mesh.colored_vertex(egui::pos2(rect.left() + u * rect.width(), rect.top() + v * rect.height()), color.into());
        }
    }
    let stride = columns + 1;
    for row in 0..rows {
        for column in 0..columns {
            let i = row * stride + column;
            mesh.add_triangle(i, i + 1, i + stride);
            mesh.add_triangle(i + 1, i + stride + 1, i + stride);
        }
    }
    painter.add(mesh);
}

/// The panel background of `theme` in light or dark, for the interface tests.
#[cfg(test)]
pub fn panel_fill(theme: ColorTheme, dark: bool) -> Color32 {
    surface(theme, dark).panel
}

fn classic_colors(dark: bool) -> Colors {
    if dark {
        Colors {
            accent: Color32::from_rgb(0x3f, 0xc1, 0x7f),
            accent_text: Color32::from_rgb(0x0d, 0x1a, 0x12),
            added: Color32::from_rgb(0x4a, 0xd0, 0x8a),
            removed: Color32::from_rgb(0xf2, 0x6d, 0x7d),
            modified: Color32::from_rgb(0x6c, 0xa6, 0xff),
            renamed: Color32::from_rgb(0xc4, 0x8c, 0xf2),
            conflict: Color32::from_rgb(0xf5, 0xa5, 0x3c),
            warning: Color32::from_rgb(0xf5, 0xb8, 0x42),
            danger: Color32::from_rgb(0xf2, 0x5f, 0x6c),
            muted: Color32::from_rgb(0x8a, 0x93, 0xa6),
            subtle_bg: Color32::from_rgb(0x1d, 0x21, 0x29),
            card_bg: Color32::from_rgb(0x20, 0x24, 0x2d),
            border: Color32::from_rgb(0x2e, 0x33, 0x3e),
            added_bg: Color32::from_rgb(0x15, 0x33, 0x24),
            removed_bg: Color32::from_rgb(0x3c, 0x1c, 0x22),
            added_word_bg: Color32::from_rgb(0x1f, 0x5a, 0x3a),
            removed_word_bg: Color32::from_rgb(0x6b, 0x26, 0x30),
            banner_bg: Color32::from_rgb(0x4a, 0x37, 0x14),
            tag: Color32::from_rgb(0x8e, 0x6d, 0x18),
            local_branch: Color32::from_rgb(0x2c, 0x7a, 0x52),
            remote_branch: Color32::from_rgb(0x2f, 0x5c, 0x9e),
            stash: Color32::from_rgb(0xe0, 0xa2, 0x3a),
        }
    } else {
        Colors {
            // Dark enough for 4.5:1 contrast on white, including small text.
            accent: Color32::from_rgb(0x15, 0x7f, 0x4b),
            accent_text: Color32::WHITE,
            added: Color32::from_rgb(0x1a, 0x8f, 0x52),
            removed: Color32::from_rgb(0xc8, 0x33, 0x45),
            modified: Color32::from_rgb(0x2f, 0x6f, 0xd6),
            renamed: Color32::from_rgb(0x8a, 0x4f, 0xc7),
            conflict: Color32::from_rgb(0xc9, 0x74, 0x0a),
            // Dark enough for small warning text on white (about 5.6:1).
            warning: Color32::from_rgb(0x8a, 0x57, 0x00),
            danger: Color32::from_rgb(0xc8, 0x33, 0x45),
            muted: Color32::from_rgb(0x5b, 0x62, 0x70),
            subtle_bg: Color32::from_rgb(0xf1, 0xf3, 0xf6),
            card_bg: Color32::WHITE,
            border: Color32::from_rgb(0xdc, 0xe0, 0xe6),
            added_bg: Color32::from_rgb(0xe3, 0xf6, 0xea),
            removed_bg: Color32::from_rgb(0xfc, 0xe6, 0xe9),
            added_word_bg: Color32::from_rgb(0xb5, 0xe8, 0xc8),
            removed_word_bg: Color32::from_rgb(0xf6, 0xbf, 0xc7),
            banner_bg: Color32::from_rgb(0xfd, 0xf0, 0xd5),
            tag: Color32::from_rgb(0xb0, 0x86, 0x14),
            local_branch: Color32::from_rgb(0x1f, 0x8a, 0x55),
            remote_branch: Color32::from_rgb(0x2f, 0x6f, 0xd6),
            // Light enough to read the white icon on it, and dark enough for the pill's white text.
            stash: Color32::from_rgb(0xb7, 0x79, 0x1f),
        }
    }
}

/// Colours for the appearance `ui` is drawn in.
pub fn of(ui: &egui::Ui) -> Colors {
    colors(ui.visuals().dark_mode)
}

/// The family for headings, branch names, and primary buttons: Inter SemiBold.
/// The gap between the window's floating cards and around them.
pub const CARD_GAP: i8 = 8;

/// A floating card: the main surface that content sits on, raised off the window's chrome with a
/// hairline edge and a soft shadow.
pub fn card(ui: &egui::Ui) -> egui::Frame {
    let c = of(ui);
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, if dark { c.border.gamma_multiply(0.9) } else { c.border }))
        .shadow(egui::epaint::Shadow {
            offset: [0, 2],
            blur: 14,
            spread: 0,
            color: if dark { Color32::from_black_alpha(90) } else { Color32::from_black_alpha(16) },
        })
        .inner_margin(Margin::same(1))
}

pub fn strong_family() -> FontFamily {
    FontFamily::Name("strong".into())
}

/// A font in the strong family, for text that should stand out.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, strong_family())
}

/// Inter for text (OFL-licensed, bundled so every system looks the same), Phosphor for icons,
/// and egui's own fonts as fallbacks for other scripts and emoji.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("inter".into(), egui::FontData::from_static(include_bytes!("../../../assets/fonts/Inter-Regular.otf")).into());
    fonts
        .font_data
        .insert("inter-semibold".into(), egui::FontData::from_static(include_bytes!("../../../assets/fonts/Inter-SemiBold.otf")).into());
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    let mut strong = vec!["inter-semibold".to_string()];
    strong.extend(fallbacks);
    fonts.families.insert(strong_family(), strong);
    add_phosphor_fonts(&mut fonts);
    // Icons in strong text resolve from Phosphor too.
    if let Some(strong) = fonts.families.get_mut(&strong_family()) {
        strong.insert(1, "phosphor".into());
    }
    ctx.set_fonts(fonts);
}

/// Registers the Phosphor icon font the same way `egui_phosphor::add_to_fonts` does: the data
/// goes under "phosphor", a `FontFamily::Name("phosphor")` is registered, and "phosphor" is
/// inserted second in the proportional family. egui-phosphor 0.14 is still built against
/// egui 0.36, so its `add_to_fonts` cannot take our `FontDefinitions`; only its font bytes
/// are used here.
fn add_phosphor_fonts(fonts: &mut egui::FontDefinitions) {
    let bytes = egui_phosphor::Variant::Regular.font_bytes();
    fonts.font_data.insert("phosphor".into(), egui::FontData::from_static(bytes).into());
    let mut keys = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    keys.insert(keys.len().min(1), "phosphor".into());
    fonts.families.insert(FontFamily::Name("phosphor".into()), keys);
    if let Some(proportional) = fonts.families.get_mut(&FontFamily::Proportional) {
        let at = proportional.len().min(1);
        proportional.insert(at, "phosphor".into());
    }
}

fn visuals(theme: ColorTheme, dark: bool) -> Visuals {
    let c = colors_for(theme, dark);
    let s = surface(theme, dark);
    let mut visuals = if dark { Visuals::dark() } else { Visuals::light() };
    visuals.window_fill = s.window;
    visuals.panel_fill = s.panel;
    visuals.extreme_bg_color = s.extreme;
    visuals.faint_bg_color = s.faint;
    let text = s.text;
    visuals.override_text_color = Some(text);
    // A dark window's edge is drawn lighter than its panels' borders, since a shadow barely
    // shows against a dark background.
    visuals.window_stroke = Stroke::new(1.0, s.window_stroke);
    // Floating windows are not modal, so nothing behind them is dimmed; a deep, soft shadow
    // lifts them clear of the main window instead.
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 36,
        spread: 2,
        color: if dark { Color32::from_black_alpha(210) } else { Color32::from_black_alpha(60) },
    };
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.selection.bg_fill = s.selection;
    visuals.selection.stroke = Stroke::new(1.0, text);
    visuals.hyperlink_color = c.modified;
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(6);
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
    visuals.widgets.inactive.weak_bg_fill = s.widget_inactive;
    visuals.widgets.inactive.bg_fill = visuals.widgets.inactive.weak_bg_fill;
    visuals.widgets.hovered.weak_bg_fill = s.widget_hovered;
    visuals.widgets.hovered.bg_fill = visuals.widgets.hovered.weak_bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, c.border);
    visuals.widgets.active.weak_bg_fill = s.widget_active;
    // A focused window's title bar is drawn in the open fill; a faint tint of the window keeps it
    // part of the window instead of a grey strip across its top.
    visuals.widgets.open.weak_bg_fill = s.faint;
    // Fields and checkboxes get a visible edge and a fill distinct from the window.
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, c.border);
    visuals.text_edit_bg_color = Some(s.text_edit_bg);
    visuals.widgets.noninteractive.fg_stroke.color = s.weak_text;
    visuals.grid.striped = false;
    visuals.table.striped = false;
    visuals
}

/// egui's own animation time, which the interface uses unless reduced motion is on.
const ANIMATION_TIME: f32 = 1.0 / 12.0;

/// Switches the interface's animations off, or back on, for every theme. Only the animation time
/// changes, so the colours and the rest of the style stay as they are.
/// Draws a ring around the focused control while focus moves by keyboard (Tab), so keyboard
/// users can see where they are; egui otherwise shows focus only as a slight change of fill.
/// A pointer press hides it again, so clicking never leaves a ring behind.
pub fn keyboard_focus_ring(ctx: &egui::Context) {
    let id = egui::Id::unique("keyboard focus");
    let mut keyboard = ctx.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    ctx.input(|input| {
        for event in &input.events {
            match event {
                egui::Event::Key { key: egui::Key::Tab, pressed: true, .. } => keyboard = true,
                egui::Event::PointerButton { pressed: true, .. } => keyboard = false,
                _ => {}
            }
        }
    });
    ctx.data_mut(|data| data.insert_temp(id, keyboard));
    if !keyboard {
        return;
    }
    let Some(response) = ctx.memory(|memory| memory.focused()).and_then(|focused| ctx.read_response(focused)) else {
        return;
    };
    let accent = colors(ctx.global_style().visuals.dark_mode).accent;
    ctx.layer_painter(response.layer_id).rect_stroke(response.rect.expand(1.0), 5.0, Stroke::new(2.0, accent), egui::StrokeKind::Outside);
}

pub fn set_reduce_motion(ctx: &egui::Context, reduce: bool) {
    let time = if reduce { 0.0 } else { ANIMATION_TIME };
    ctx.all_styles_mut(|style| style.animation_time = time);
}

/// Buttons drawn as egui draws them, except that menu items get room around their text and a small button with a visible frame keeps some
/// room around its text. egui gives small buttons no top or bottom padding, which suits a link in
/// running text but makes a framed button's border touch its label.
struct ButtonStyles;

/// The room kept above and below a framed small button's text, and the least on either side.
const SMALL_BUTTON_PADDING: egui::Vec2 = egui::vec2(8.0, 2.0);

/// The least room around an item's text in a menu or dropdown. egui's menu style leaves two
/// points at the sides and none above or below, so the highlight hugs the label.
const MENU_ITEM_PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);

fn in_menu(stack: &egui::UiStack) -> bool {
    stack.iter().any(|frame| matches!(frame.kind(), Some(egui::UiKind::Menu | egui::UiKind::Popup)))
}

fn at_least(margin: &mut egui::Margin, padding: egui::Vec2) {
    let (x, y) = (padding.x as i8, padding.y as i8);
    margin.top = margin.top.max(y);
    margin.bottom = margin.bottom.max(y);
    margin.left = margin.left.max(x);
    margin.right = margin.right.max(x);
}

impl egui::theme::StyleProvider<egui::widget_style::ButtonStyle> for ButtonStyles {
    fn style(&mut self, args: &egui::widget_style::StyleArgs<'_>) -> egui::widget_style::ButtonStyle {
        use egui::class::HasClasses as _;
        let mut style = egui::theme::StyleProvider::<egui::widget_style::ButtonStyle>::style(&mut egui::theme::DefaultStyle, args);
        let framed = args.classes.has_class(&egui::Button::CLASS_FRAME)
            || (!args.classes.has_class(&egui::Button::CLASS_NO_FRAME) && args.style.visuals.button_frame);
        let margin = &mut style.atom_layout.frame.inner_margin;
        if in_menu(args.stack) {
            at_least(margin, MENU_ITEM_PADDING);
        } else if framed && args.classes.has_class(&egui::Button::CLASS_SMALL) {
            at_least(margin, SMALL_BUTTON_PADDING);
        }
        style
    }
}

pub fn apply(ctx: &egui::Context, appearance: Appearance) {
    ctx.add_widget_theme::<egui::widget_style::ButtonStyle>(ButtonStyles);
    let theme = match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    };
    ctx.set_theme(theme);
    ctx.set_visuals_of(egui::Theme::Dark, visuals(color_theme_for(true), true));
    ctx.set_visuals_of(egui::Theme::Light, visuals(color_theme_for(false), false));
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(17.0, strong_family())),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.window_margin = Margin::same(14);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.interact_size.y = 24.0;
        style.spacing.scroll.floating = true;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The WCAG contrast ratio between two colours, from 1 to 21.
    fn contrast(a: Color32, b: Color32) -> f32 {
        fn luminance(c: Color32) -> f32 {
            let channel = |value: u8| {
                let v = f32::from(value) / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
        }
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_colour_theme_keeps_text_and_accents_readable() {
        for theme in ColorTheme::ALL {
            for dark in [false, true] {
                let s = surface(theme, dark);
                let c = colors_for(theme, dark);
                let name = format!("{theme:?} {}", if dark { "dark" } else { "light" });
                assert!(contrast(s.text, s.window) >= 7.0, "{name}: text on the window");
                assert!(contrast(c.accent, s.window) >= 4.5, "{name}: accent on the window");
                assert!(contrast(c.accent_text, c.accent) >= 4.5, "{name}: text on the accent");
                assert!(contrast(c.muted, s.window) >= 4.5, "{name}: muted text on the window");
                // The sidebars sit straight on the backdrop, so text must hold across all of it.
                for (corner, fill) in [s.panel].into_iter().chain(s.backdrop).enumerate() {
                    assert!(contrast(s.text, fill) >= 7.0, "{name}: text on backdrop {corner}");
                    assert!(contrast(c.accent, fill) >= 4.5, "{name}: accent on backdrop {corner}");
                    assert!(contrast(c.muted, fill) >= 4.5, "{name}: muted text on backdrop {corner}");
                    assert!(contrast(s.weak_text, fill) >= 4.5, "{name}: weak text on backdrop {corner}");
                }
                assert!(contrast(c.danger, s.window) >= 3.0, "{name}: danger on the window");
            }
        }
    }

    #[test]
    fn classic_keeps_the_original_colours() {
        let dark = colors_for(ColorTheme::Classic, true);
        assert_eq!(dark.accent, Color32::from_rgb(0x3f, 0xc1, 0x7f));
        assert_eq!(dark.accent_text, Color32::from_rgb(0x0d, 0x1a, 0x12));
        assert_eq!(dark.subtle_bg, Color32::from_rgb(0x1d, 0x21, 0x29));
        assert_eq!(dark.border, Color32::from_rgb(0x2e, 0x33, 0x3e));
        let light = colors_for(ColorTheme::Classic, false);
        assert_eq!(light.accent, Color32::from_rgb(0x15, 0x7f, 0x4b));
        assert_eq!(light.accent_text, Color32::WHITE);
        assert_eq!(light.border, Color32::from_rgb(0xdc, 0xe0, 0xe6));
        assert_eq!(light.card_bg, Color32::WHITE);

        let dark_surface = surface(ColorTheme::Classic, true);
        assert_eq!(dark_surface.window, Color32::from_rgb(0x1a, 0x1d, 0x24));
        assert_eq!(dark_surface.panel, Color32::from_rgb(0x13, 0x15, 0x19));
        assert_eq!(dark_surface.selection, Color32::from_rgb(0x1f, 0x4f, 0x3a));
        assert_eq!(dark_surface.window_stroke, Color32::from_rgb(0x4a, 0x52, 0x60));
        let light_surface = surface(ColorTheme::Classic, false);
        assert_eq!(light_surface.panel, Color32::from_rgb(0xf2, 0xf3, 0xf6));
        assert_eq!(light_surface.selection, Color32::from_rgb(0xcf, 0xef, 0xdc));
        assert_eq!(light_surface.weak_text, Color32::from_rgb(0x4a, 0x50, 0x5c));
    }

    #[test]
    fn pastel_themes_change_the_panel_and_leave_classic_alone() {
        for theme in ColorTheme::ALL.into_iter().filter(|theme| *theme != ColorTheme::Classic) {
            for dark in [false, true] {
                assert_ne!(panel_fill(theme, dark), panel_fill(ColorTheme::Classic, dark), "{theme:?} tints the panel");
            }
        }
        assert_eq!(ColorTheme::default(), ColorTheme::Classic);
        assert_eq!(ColorTheme::Classic.sprig_hue(), None);
        assert_eq!(ColorTheme::Blossom.sprig_hue(), Some(335.0));
        assert_eq!(ColorTheme::Mint.sprig_hue(), Some(165.0));
        assert_eq!(ColorTheme::Lavender.sprig_hue(), Some(262.0));
        assert_eq!(ColorTheme::Peach.sprig_hue(), Some(22.0));
        assert_eq!(ColorTheme::Sky.sprig_hue(), Some(205.0));
    }
}
