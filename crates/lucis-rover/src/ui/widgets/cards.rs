use eframe::egui::{self, RichText, Ui};

use crate::theme::Theme;

pub(crate) fn card(
    ui: &mut Ui,
    t: &Theme,
    min_h: f32,
    margin: egui::Margin,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius())
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(min_h);
            add(ui);
        });
}

pub(crate) fn empty_state(ui: &mut Ui, t: &Theme, title: &str, detail: &str) {
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).size(t.label() + 3.0));
        ui.label(RichText::new(detail).color(t.muted));
    });
}
