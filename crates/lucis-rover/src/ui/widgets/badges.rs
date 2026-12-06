use eframe::egui::{self, Color32, FontId, Id, Pos2, Rect, RichText, Stroke, StrokeKind, Ui, Vec2};

use crate::theme::{self, Theme};

pub(crate) fn label_badge(ui: &mut Ui, g: char, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(g.to_string())
                .font(theme::icon_font(14.0))
                .color(color),
        );
        ui.label(RichText::new(text).color(color).strong());
    });
}

pub(crate) fn badge_dot(ui: &Ui, right: f32, y: f32, radius: f32, color: Color32) -> f32 {
    ui.painter()
        .circle_filled(Pos2::new(right - 4.0, y), radius, color);
    14.0
}

pub(crate) fn letter_badge(
    ui: &Ui,
    right: f32,
    y: f32,
    letter: &str,
    color: Color32,
    t: &Theme,
) -> f32 {
    let rect = Rect::from_center_size(Pos2::new(right - 6.0, y), Vec2::new(12.0, 16.0));
    theme::paint_text(
        ui,
        rect,
        letter,
        FontId::monospace(t.font - 2.0),
        color,
        false,
    );
    16.0
}

pub(crate) fn pointer_badge(ctx: &egui::Context, p: Pos2, line: String, id: Id) {
    let t = Theme::get(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
    let galley = painter.layout_no_wrap(line, FontId::proportional(t.small() + 1.0), t.text);
    let rect = Rect::from_min_size(p + egui::vec2(18.0, 18.0), galley.size())
        .expand2(egui::vec2(10.0, 6.0));
    painter.rect(
        rect,
        6,
        t.glass_fill(),
        Stroke::new(1.0, t.line),
        StrokeKind::Outside,
    );
    painter.galley(
        rect.min + egui::vec2(10.0, 6.0),
        galley,
        Color32::PLACEHOLDER,
    );
}
