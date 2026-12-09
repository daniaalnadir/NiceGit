//! The right-click menu of every text field: Cut, Copy, Paste and Select All.
//!
//! egui's text fields have no context menu, so people who paste with the mouse found that nothing
//! happened. Rather than adding a menu to each field, the menu is found for whichever field was
//! right-clicked: a text field is the widget under the pointer with saved `TextEdit` state. Each
//! choice focuses that field and hands it the same event the keyboard shortcut would, at the start
//! of the next frame, so the field's own editing rules (selection, single line, password) apply.

use egui::text::CCursorRange;
use egui::{Context, Event, Id, Key, Modifiers, PointerButton, Pos2};
use egui_phosphor::regular as icon;

use crate::app::NiceGitApp;
use crate::i18n::tr;

/// The open menu and the events waiting for the next frame.
#[derive(Default)]
pub struct TextMenu {
    /// The field the menu belongs to, where it opened, and the field's selection then.
    open: Option<(Id, Pos2, Option<CCursorRange>)>,
    /// The field to hand `events` to, once it has focus.
    target: Option<Id>,
    events: Vec<Event>,
    /// A right-pressed field's selection from before the press, which egui collapses to a cursor;
    /// the menu restores it so Cut and Copy act on what was selected.
    kept_selection: Option<(Id, Option<CCursorRange>)>,
}

/// The text on the system clipboard, if any.
fn clipboard_text() -> Option<String> {
    #[cfg(test)]
    {
        TEST_CLIPBOARD.with(|text| text.borrow().clone())
    }
    #[cfg(not(test))]
    {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }
}

#[cfg(test)]
thread_local! {
    /// What `clipboard_text` returns in tests, which never touch the real clipboard.
    pub static TEST_CLIPBOARD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The text field under `pos`: the front-most widget there that has text-field state, among the
/// widgets laid out this frame or, before any are, the last frame.
fn text_field_at(ctx: &Context, pos: Pos2, last_frame: bool) -> Option<Id> {
    let layer = ctx.layer_id_at(pos)?;
    let ids: Vec<Id> = ctx.viewport(|viewport| {
        let pass = if last_frame { &viewport.prev_pass } else { &viewport.this_pass };
        pass.widgets.get_layer(layer).filter(|widget| widget.interact_rect.contains(pos)).map(|widget| widget.id).collect()
    });
    ids.into_iter().rev().find(|id| egui::TextEdit::load_state(ctx, *id).is_some())
}

impl NiceGitApp {
    /// Hands the events chosen in the menu to their field. Runs before anything is drawn, so the
    /// field, focused since the menu closed, reads them as it draws.
    pub fn text_menu_events(&mut self, ctx: &Context) {
        // Note the selection of a field being right-pressed, before the field collapses it.
        let right_press =
            ctx.input(|input| input.pointer.button_pressed(PointerButton::Secondary).then(|| input.pointer.interact_pos()).flatten());
        if let Some(id) = right_press.and_then(|pos| text_field_at(ctx, pos, true)) {
            let selection = egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range());
            self.text_menu.kept_selection = Some((id, selection));
        }
        // Escape closes only the menu, before a dialog behind it can take the key.
        if self.text_menu.open.is_some() && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            self.text_menu.open = None;
            ctx.request_repaint();
        }
        let Some(target) = self.text_menu.target else { return };
        if !ctx.memory(|memory| memory.has_focus(target)) {
            // Focus moves at the start of a frame; the events wait one frame for it.
            ctx.memory_mut(|memory| memory.request_focus(target));
            ctx.request_repaint();
            return;
        }
        let events = std::mem::take(&mut self.text_menu.events);
        self.text_menu.target = None;
        ctx.input_mut(|input| input.events.extend(events));
        ctx.request_repaint();
    }

    /// Opens the menu on a right-click over a text field, and draws it while open. Runs after
    /// everything else, so the field under the pointer has been laid out this frame.
    pub fn text_menu(&mut self, ctx: &Context) {
        let clicked = ctx.input(|input| input.pointer.secondary_clicked().then(|| input.pointer.interact_pos()).flatten());
        if let Some(pos) = clicked {
            // A field with its own menu keeps it.
            if let Some(id) = text_field_at(ctx, pos, false).filter(|_| !egui::Popup::is_any_open(ctx)) {
                ctx.memory_mut(|memory| memory.request_focus(id));
                let kept = self.text_menu.kept_selection.take().filter(|(kept, _)| *kept == id).map(|(_, selection)| selection);
                let selection = kept.unwrap_or_else(|| egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range()));
                self.text_menu.open = Some((id, pos, selection));
            } else {
                self.text_menu.open = None;
            }
        }
        let Some((id, pos, selection)) = self.text_menu.open else { return };
        // The field keeps the selection the menu opened with, which the pointer would otherwise collapse.
        if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
            if state.cursor.char_range() != selection {
                state.cursor.set_char_range(selection);
                state.store(ctx, id);
            }
        }
        let selected = selection.is_some_and(|range| !range.is_empty());
        let mut chosen: Option<Vec<Event>> = None;
        let area = egui::Area::new(Id::unique("text-field-menu")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(160.0);
                let item = |ui: &mut egui::Ui, glyph: &str, label: &str, shortcut: &str, enabled: bool| {
                    let text = format!("{glyph}  {label}");
                    ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(shortcut)).clicked()
                };
                let command = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
                if item(ui, icon::SCISSORS, tr("Cut"), &format!("{command}X"), selected) {
                    chosen = Some(vec![Event::Cut]);
                }
                if item(ui, icon::COPY, tr("Copy"), &format!("{command}C"), selected) {
                    chosen = Some(vec![Event::Copy]);
                }
                if item(ui, icon::CLIPBOARD_TEXT, tr("Paste"), &format!("{command}V"), true) {
                    chosen = Some(clipboard_text().filter(|text| !text.is_empty()).map(Event::Paste).into_iter().collect());
                }
                ui.separator();
                if item(ui, icon::SELECTION_ALL, tr("Select All"), &format!("{command}A"), true) {
                    chosen = Some(vec![Event::Key {
                        key: Key::A,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    }]);
                }
            });
        });
        if let Some(events) = chosen {
            self.text_menu = TextMenu { open: None, target: Some(id), events, kept_selection: None };
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
            return;
        }
        // A click elsewhere closes the menu without doing anything; Escape is handled first thing.
        let pressed_elsewhere = ctx.input(|input| {
            input.pointer.any_pressed()
                && clicked.is_none()
                && input.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p))
        });
        if pressed_elsewhere {
            self.text_menu.open = None;
        }
    }
}
