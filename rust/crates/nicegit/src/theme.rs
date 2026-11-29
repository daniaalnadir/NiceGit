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

    /// The theme's signature colour, shown beside its name in Settings.
    pub fn swatch(self) -> Color32 {
        match self {
            ColorTheme::Classic => Color32::from_rgb(0x3f, 0xc1, 0x7f),
            ColorTheme::Blossom => Color32::from_rgb(0xf9, 0xb8, 0xd0),
            ColorTheme::Mint => Color32::from_rgb(0xa8, 0xe6, 0xcf),
            ColorTheme::Lavender => Color32::from_rgb(0xcb, 0xb8, 0xf5),
            ColorTheme::Peach => Color32::from_rgb(0xff, 0xc9, 0xa3),
            ColorTheme::Sky => Color32::from_rgb(0xa8, 0xd8, 0xf5),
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

pub fn set_color_theme(theme: ColorTheme) {
    COLOR_THEME.store(theme as u8, Ordering::Relaxed);
}

pub fn color_theme() -> ColorTheme {
    ColorTheme::ALL.get(COLOR_THEME.load(Ordering::Relaxed) as usize).copied().unwrap_or_default()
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

const PASTEL: [Color32; 8] = [
    Color32::from_rgb(0xf4, 0xa6, 0xc0),
    Color32::from_rgb(0x9e, 0xe3, 0xc5),
    Color32::from_rgb(0xb9, 0xa6, 0xe8),
    Color32::from_rgb(0xff, 0xc0, 0x9a),
    Color32::from_rgb(0x9f, 0xd3, 0xf2),
    Color32::from_rgb(0xf6, 0xe0, 0x8a),
    Color32::from_rgb(0x8a, 0xdf, 0xe0),
    Color32::from_rgb(0xb5, 0xb0, 0xc8),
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
    let colors = graph_palette().colors();
    colors[index % colors.len()]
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
    colors_for(color_theme(), dark)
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

fn tint(theme: ColorTheme, dark: bool) -> Option<Tint> {
    let (accent, accent_text, muted, subtle_bg, card_bg, border) = match (theme, dark) {
        (ColorTheme::Classic, _) => return None,
        // Light: the accent is a deep tone of the hue, so it reads as text on the pastel panels.
        (ColorTheme::Blossom, false) => (0xa3285e, 0xffffff, 0x7a5566, 0xf9e8ef, 0xffffff, 0xebd3dd),
        (ColorTheme::Mint, false) => (0x14704f, 0xffffff, 0x4f6b60, 0xe3f5ec, 0xffffff, 0xd2eadf),
        (ColorTheme::Lavender, false) => (0x5b3db0, 0xffffff, 0x6a5e8a, 0xeeeaf8, 0xffffff, 0xddd6f0),
        (ColorTheme::Peach, false) => (0x9c4208, 0xffffff, 0x7a5440, 0xf9eadf, 0xffffff, 0xeedbcb),
        (ColorTheme::Sky, false) => (0x1e5f96, 0xffffff, 0x4d6578, 0xe3f0fa, 0xffffff, 0xd0e4f3),
        // Dark: a pastel accent, with dark text on it.
        (ColorTheme::Blossom, true) => (0xf5a9c8, 0x2a1520, 0xa88c9a, 0x2a2026, 0x2c2228, 0x3d2f37),
        (ColorTheme::Mint, true) => (0xa8e6cf, 0x0d2319, 0x93afa3, 0x1e2925, 0x1f2a25, 0x2a3b34),
        (ColorTheme::Lavender, true) => (0xc9b6f2, 0x1e1233, 0x9d92bd, 0x252032, 0x262235, 0x332e47),
        (ColorTheme::Peach, true) => (0xf7c4a0, 0x2a1608, 0xa89080, 0x2a221c, 0x2c241e, 0x3b3029),
        (ColorTheme::Sky, true) => (0xa8d8f5, 0x0e2233, 0x8da6ba, 0x1e2936, 0x202c3a, 0x2b3a4b),
    };
    Some(Tint {
        accent: hex(accent),
        accent_text: hex(accent_text),
        muted: hex(muted),
        subtle_bg: hex(subtle_bg),
        card_bg: hex(card_bg),
        border: hex(border),
    })
}

/// A colour from its `0xRRGGBB` value.
fn hex(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// The backgrounds, text, and widget fills of the interface, for one colour theme and appearance.
struct Surface {
    window: Color32,
    panel: Color32,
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
    // Each row is window, panel, extreme, faint, text, selection, inactive, hovered, active,
    // text edit, window stroke, and weak text, as `0xRRGGBB` values.
    let v: [u32; 12] = match (theme, dark) {
        (ColorTheme::Classic, true) => {
            [0x1a1d24, 0x131519, 0x101217, 0x1e222a, 0xe4e7ee, 0x1f4f3a, 0x252a34, 0x2e3440, 0x363d4b, 0x12141a, 0x4a5260, 0xa3abbb]
        }
        (ColorTheme::Classic, false) => {
            [0xffffff, 0xf2f3f6, 0xffffff, 0xf1f3f6, 0x1f232b, 0xcfefdc, 0xeceef2, 0xe2e6ec, 0xd8dde5, 0xfbfcfd, 0xdce0e6, 0x4a505c]
        }
        (ColorTheme::Blossom, false) => {
            [0xfffafc, 0xfdf3f7, 0xffffff, 0xf9e8ef, 0x2e1b26, 0xf7d3e2, 0xf5e4ec, 0xefd7e3, 0xe6c8d7, 0xfffcfd, 0xebd3dd, 0x6e4e5f]
        }
        (ColorTheme::Blossom, true) => {
            [0x241b20, 0x1e171b, 0x150f13, 0x2a2026, 0xf6e6ee, 0x4d2c3e, 0x2e2329, 0x3a2c34, 0x47363f, 0x150f13, 0x5a4550, 0xbfa4b2]
        }
        (ColorTheme::Mint, false) => {
            [0xf9fffc, 0xeff9f5, 0xffffff, 0xe3f5ec, 0x1a2e27, 0xcfefe0, 0xe6f4ed, 0xdcefe6, 0xd0e9dd, 0xfbfefd, 0xd2eadf, 0x4f6b60]
        }
        (ColorTheme::Mint, true) => {
            [0x19231f, 0x151d1a, 0x0f1512, 0x1e2925, 0xe3f5ee, 0x1f4b3b, 0x22302a, 0x2b3b34, 0x35463f, 0x0f1512, 0x3e5249, 0xb0c9be]
        }
        (ColorTheme::Lavender, false) => {
            [0xfcfbff, 0xf6f4fc, 0xffffff, 0xeeeaf8, 0x25193a, 0xe0d8f7, 0xeeebf8, 0xe5dff5, 0xdbd3f0, 0xfdfcff, 0xddd6f0, 0x5e5278]
        }
        (ColorTheme::Lavender, true) => {
            [0x201c2b, 0x1a1724, 0x13111b, 0x252032, 0xece8f8, 0x3a3060, 0x2a2540, 0x352f4e, 0x403a5c, 0x13111b, 0x4a4262, 0xb7aed2]
        }
        (ColorTheme::Peach, false) => {
            [0xfffbf7, 0xfdf5ef, 0xffffff, 0xf9eadf, 0x3a2416, 0xf8dcc4, 0xf5e8dc, 0xeedbc8, 0xe6cbb3, 0xfffcf9, 0xeedbcb, 0x7a5440]
        }
        (ColorTheme::Peach, true) => {
            [0x261e19, 0x1f1915, 0x16110d, 0x2a221c, 0xf7e9df, 0x4a3322, 0x2f2620, 0x3b2f27, 0x48392f, 0x16110d, 0x5c4a3b, 0xc8ae9c]
        }
        (ColorTheme::Sky, false) => {
            [0xf9fcff, 0xf0f7fc, 0xffffff, 0xe3f0fa, 0x1b2a3a, 0xcde6f7, 0xe5f0f9, 0xdaebf7, 0xcfe3f3, 0xfbfdff, 0xd0e4f3, 0x4d6578]
        }
        (ColorTheme::Sky, true) => {
            [0x1a2430, 0x151d27, 0x0f151d, 0x1e2936, 0xe4eef8, 0x1f4262, 0x223040, 0x2c3b4d, 0x37475a, 0x0f151d, 0x3e5066, 0xafc4d6]
        }
    };
    Surface {
        window: hex(v[0]),
        panel: hex(v[1]),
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
    visuals.striped = false;
    visuals
}

/// egui's own animation time, which the interface uses unless reduced motion is on.
const ANIMATION_TIME: f32 = 1.0 / 12.0;

/// Switches the interface's animations off, or back on, for every theme. Only the animation time
/// changes, so the colours and the rest of the style stay as they are.
pub fn set_reduce_motion(ctx: &egui::Context, reduce: bool) {
    let time = if reduce { 0.0 } else { ANIMATION_TIME };
    ctx.all_styles_mut(|style| style.animation_time = time);
}

pub fn apply(ctx: &egui::Context, appearance: Appearance) {
    let theme = match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    };
    ctx.set_theme(theme);
    let theme = color_theme();
    ctx.set_visuals_of(egui::Theme::Dark, visuals(theme, true));
    ctx.set_visuals_of(egui::Theme::Light, visuals(theme, false));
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
                assert!(contrast(s.text, s.panel) >= 7.0, "{name}: text on the panel");
                assert!(contrast(s.text, s.window) >= 7.0, "{name}: text on the window");
                assert!(contrast(c.accent, s.window) >= 4.5, "{name}: accent on the window");
                assert!(contrast(c.accent, s.panel) >= 4.5, "{name}: accent on the panel");
                assert!(contrast(c.accent_text, c.accent) >= 4.5, "{name}: text on the accent");
                assert!(contrast(c.muted, s.panel) >= 4.5, "{name}: muted text on the panel");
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
