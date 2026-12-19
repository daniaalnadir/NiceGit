//! Shared desktop window chrome and section navigation.
use super::{reading_style, section_button, settings_window::NAV_WIDTH};
use egui::{Context, Frame, Id, Ui};

pub(crate) fn frame(ctx: &Context) -> Frame {
    Frame::window(&ctx.global_style()).inner_margin(egui::Margin::symmetric(16, 12))
}

pub(crate) fn modal<R>(ctx: &Context, id: Id, body: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    egui::Modal::new(id).frame(frame(ctx)).show(ctx, |ui| {
        reading_style(ui);
        body(ui)
    })
}

/// Long forms retain a single scroll position. At narrow widths the navigator
/// moves above the content so it never steals room from the fields.
pub(crate) fn sections<const N: usize>(ui: &mut Ui, pages: [(&str, &str); N], body: impl FnOnce(&mut Ui, &mut Anchors<N>)) {
    let id = ui.scope_id().with("window sections");
    let selected = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(N - 1);
    let mut anchors = Anchors { target: None, tops: [f32::INFINITY; N] };
    let narrow = ui.available_width() < 695.;
    let navigation = |ui: &mut Ui| {
        let mut jump = None;
        for (i, (icon, name)) in pages.iter().enumerate() {
            let response =
                if narrow { ui.selectable_label(i == selected, *name) } else { section_button(ui, icon, name, i == selected, NAV_WIDTH) };
            if response.clicked() {
                jump = Some(i);
            }
        }
        jump
    };
    if narrow {
        anchors.target = ui.horizontal_wrapped(navigation).inner;
        ui.separator();
    }
    ui.horizontal_top(|ui| {
        let height = ui.available_height().max(100.);
        if !narrow {
            ui.vertical(|ui| {
                ui.set_width(NAV_WIDTH);
                ui.spacing_mut().item_spacing.y = 4.;
                ui.add_space(2.);
                anchors.target = navigation(ui);
            });
        }
        let rule = (!narrow).then(|| ui.allocate_exact_size(egui::vec2(9., 0.), egui::Sense::hover()).0);
        let scroll =
            egui::ScrollArea::vertical().id_salt("section content").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 12.).max(160.));
                    ui.spacing_mut().item_spacing.y = 6.;
                    body(ui, &mut anchors);
                });
            });
        if let Some(rule) = rule {
            ui.painter().vline(rule.center().x, rule.top()..=scroll.inner_rect.bottom(), ui.visuals().widgets.noninteractive.bg_stroke);
        }
        let viewport = scroll.inner_rect;
        let remaining = scroll.content_size.y - viewport.height() - scroll.state.clamped_offset().y;
        let active = anchors.tops.iter().rposition(|y| *y <= viewport.top() + 24.).unwrap_or(0);
        let next = anchors.target.unwrap_or_else(|| {
            if remaining > 1. {
                active
            } else if anchors.tops[selected] >= viewport.top() - 24. {
                selected
            } else {
                N - 1
            }
        });
        if next != selected {
            ui.data_mut(|d| d.insert_temp(id, next));
            ui.ctx().request_repaint();
        }
    });
}

pub(crate) struct Anchors<const N: usize> {
    target: Option<usize>,
    tops: [f32; N],
}
impl<const N: usize> Anchors<N> {
    pub fn requested(&self, index: usize) -> bool {
        self.target == Some(index)
    }
    pub fn mark(&mut self, ui: &mut Ui, index: usize) {
        if index > 0 {
            ui.add_space(8.);
            ui.separator();
            ui.add_space(5.);
        }
        self.tops[index] = ui.cursor().top();
        if self.requested(index) {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
    }
}

/// Independent pages retain their own scroll positions and only draw the active view.
pub(crate) fn pages<T: Copy + Eq>(ui: &mut Ui, active: T, items: &[(T, &str, &str)], body: impl FnOnce(&mut Ui, T)) -> T {
    let wide = ui.available_width() >= 695.;
    let mut chosen = active;
    let nav = |ui: &mut Ui, chosen: &mut T| {
        for &(value, icon, label) in items {
            let response = if wide {
                section_button(ui, icon, label, *chosen == value, NAV_WIDTH)
            } else {
                ui.selectable_label(*chosen == value, label)
            };
            if response.clicked() {
                *chosen = value;
            }
        }
    };
    if !wide {
        ui.horizontal_wrapped(|ui| nav(ui, &mut chosen));
        ui.separator();
    }
    ui.horizontal_top(|ui| {
        if wide {
            ui.vertical(|ui| {
                ui.set_width(NAV_WIDTH);
                ui.spacing_mut().item_spacing.y = 4.;
                ui.add_space(2.);
                nav(ui, &mut chosen);
            });
            ui.separator();
        }
        let index = items.iter().position(|(v, _, _)| *v == chosen);
        egui::ScrollArea::vertical().id_salt(("window page", index)).auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 12.).max(180.));
                body(ui, chosen);
            });
        });
    });
    chosen
}
