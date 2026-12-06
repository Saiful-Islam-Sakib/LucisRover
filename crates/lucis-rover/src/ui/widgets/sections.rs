use eframe::egui::{Color32, FontId, RichText, Ui};

use crate::{fonts, theme::Theme};

pub(crate) fn heading(ui: &mut Ui, t: &Theme, label: &str) {
    ui.add_space(14.0);
    ui.label(
        RichText::new(label.to_uppercase())
            .font(FontId::new(t.small() - 0.5, fonts::semibold()))
            .color(t.muted),
    );
    ui.add_space(5.0);
}

pub(crate) fn section(ui: &mut Ui, t: &Theme, title: &str, color: Color32) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(t.small()).strong().color(color));
    ui.add_space(2.0);
}

pub(crate) fn section_with(ui: &mut Ui, title: &str, t: &Theme, extra: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(t.font, fonts::semibold()))
                .color(t.muted),
        );
        extra(ui);
    });
    ui.add_space(6.0);
}
