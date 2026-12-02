//! Interface tests for the colour themes chosen in Settings, built on the helpers in `ui_tests`.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;

use crate::theme::{self, ColorTheme};
use crate::ui_tests::*;

#[test]
fn settings_choose_a_colour_theme_and_paint_the_panels_in_it() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    wait(&mut harness, "the Settings window", |h| h.query_by_label("Blossom").is_some());
    settle(&mut harness);
    assert_eq!(harness.state().settings.color_theme, ColorTheme::Classic, "Classic is the default");

    harness.get_by_label("Blossom").click();
    settle(&mut harness);
    assert_eq!(harness.state().settings.color_theme, ColorTheme::Blossom, "the Blossom button chooses the theme");

    // The panels are painted in the theme's colour for whichever appearance is showing.
    let ctx = harness.ctx.clone();
    let dark = ctx.global_style().visuals.dark_mode;
    assert_eq!(
        ctx.global_style().visuals.panel_fill,
        theme::panel_fill(ColorTheme::Blossom, dark),
        "the panels take Blossom's colour in {} mode",
        if dark { "dark" } else { "light" }
    );
}

#[test]
fn a_different_theme_can_be_chosen_for_dark_mode() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);

    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    wait(&mut harness, "the Settings window", |h| h.query_by_label("Blossom").is_some());
    settle(&mut harness);
    assert!(harness.query_by_label("Dark mode theme").is_none(), "one row of themes until asked for two");
    harness.get_by_label("Blossom").click();
    harness.get_by_label("Use a different theme in dark mode").click();
    wait(&mut harness, "the dark mode themes", |h| h.query_by_label("Dark mode theme").is_some());
    // The second row's Lavender is the dark mode choice.
    harness.get_all_by_label("Lavender").last().expect("the dark mode Lavender").click();
    settle(&mut harness);
    let settings = &harness.state().settings;
    assert!(settings.use_dark_theme);
    assert_eq!(settings.color_theme, ColorTheme::Blossom, "light mode keeps Blossom");
    assert_eq!(settings.dark_color_theme, ColorTheme::Lavender);

    // Each appearance's visuals are built from its own theme.
    let ctx = harness.ctx.clone();
    assert_eq!(ctx.style_of(egui::Theme::Light).visuals.panel_fill, theme::panel_fill(ColorTheme::Blossom, false));
    assert_eq!(ctx.style_of(egui::Theme::Dark).visuals.panel_fill, theme::panel_fill(ColorTheme::Lavender, true));
}
