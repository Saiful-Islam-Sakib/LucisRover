use eframe::egui::{Color32, FontId, RichText, Sense, Ui, Vec2};

use crate::{
    fonts,
    theme::{self, Theme, glyph},
};

pub(crate) fn heading(ui: &mut Ui, t: &Theme, label: &str) {
    ui.add_space(14.0);
    ui.label(heading_text(t, label));
    ui.add_space(5.0);
}

/// A `heading` with an info icon after it that shows `tip` on hover.
pub(crate) fn heading_with_tip(ui: &mut Ui, t: &Theme, label: &str, tip: impl FnOnce(&mut Ui)) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(heading_text(t, label));
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        theme::paint_glyph(ui, rect.center(), glyph::INFO, 11.0, t.muted);
        resp.on_hover_ui(|ui| {
            ui.set_max_width(340.0);
            tip(ui);
        });
    });
    ui.add_space(5.0);
}

fn heading_text(t: &Theme, label: &str) -> RichText {
    RichText::new(label.to_uppercase())
        .font(FontId::new(t.small() - 0.5, fonts::semibold()))
        .color(t.muted)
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
