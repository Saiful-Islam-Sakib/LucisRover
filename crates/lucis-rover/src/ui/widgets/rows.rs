use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::theme::Theme;

pub(crate) fn grid_row(ui: &mut Ui, t: &Theme, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(label).color(t.muted));
    ui.horizontal_wrapped(value);
    ui.end_row();
}

pub(crate) fn setting_row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius() as u8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 200.0).max(180.0));
                    ui.label(RichText::new(title).color(t.text));
                    if !desc.is_empty() {
                        ui.label(RichText::new(desc).size(t.small()).color(t.muted));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), control);
            });
        });
}
