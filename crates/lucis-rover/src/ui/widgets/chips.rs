use eframe::egui::{
    self, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::theme::{self, Theme};

use super::field_fill;

pub(crate) fn chip(ui: &mut Ui, t: &Theme, label: &str, on: bool) -> Response {
    let font = FontId::proportional(t.small() + 1.0);
    let color = if on { t.accent } else { t.text };
    let g = theme::galley(ui, label, font, color, f32::INFINITY);
    let size = Vec2::new(g.size().x + 24.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let radius = CornerRadius::same(14);
    if on {
        theme::gloss_fill(ui.painter(), rect, 14.0, t.accent_soft, t);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    } else {
        let fill = if resp.hovered() {
            t.hover
        } else {
            field_fill(t)
        };
        theme::gloss_fill(ui.painter(), rect, 14.0, fill, t);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, t.line), StrokeKind::Inside);
    }
    ui.painter()
        .galley(rect.center() - g.size() / 2.0, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn info_chip(ui: &mut Ui, t: &Theme, label: &str) -> Response {
    let font = FontId::proportional(t.font - 2.0);
    let g = theme::galley(ui, label, font, t.text, f32::INFINITY);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 16.0, 22.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, t.round(6.0, 22.0), t.accent.gamma_multiply(0.18));
    ui.painter()
        .galley(rect.center() - g.size() / 2.0, g, t.text);
    resp
}

pub(crate) fn pill_at(ui: &Ui, right: f32, y: f32, label: &str, c: Color32, t: &Theme) -> f32 {
    let font = FontId::proportional(t.font - 3.0);
    let g = theme::galley(ui, label, font, c, f32::INFINITY);
    let size = Vec2::new(g.size().x + 12.0, 17.0);
    let rect = Rect::from_min_size(Pos2::new(right - size.x, y - size.y / 2.0), size);
    ui.painter()
        .rect_filled(rect, t.round(5.0, size.y), c.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, c);
    size.x
}

pub(crate) fn pill(ui: &mut Ui, label: &str, c: Color32, t: &Theme) {
    let font = FontId::proportional(t.font - 2.5);
    let g = theme::galley(ui, label, font, c, f32::INFINITY);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 14.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, t.round(5.0, 20.0), c.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, c);
}
