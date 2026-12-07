//! Text layout, highlights, gloss and fallback file/folder artwork.

use super::{
    colors::hex,
    glyphs::{glyph, paint_glyph},
    palette::file_type_color,
    tokens::Theme,
};
use crate::fonts;
use egui::{
    Align2, Color32, FontId, Galley, Pos2, Rect, Response, Stroke, Ui, Vec2,
    text::{LayoutJob, TextWrapping},
};
use std::sync::Arc;

/// Single-line text, truncated with an ellipsis to `max_width`.
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints truncated text vertically centered in `rect`, left or right aligned.
pub fn paint_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) -> bool {
    let g = galley(ui, text, font, color, rect.width());
    let elided = g.elided;
    let x = if right {
        rect.right() - g.size().x
    } else {
        rect.left()
    };
    let pos = Pos2::new(x, rect.center().y - g.size().y / 2.0);
    ui.painter().galley(pos, g, color);
    elided
}

/// Hover/press highlight; a pill in the Liquid Glass look.
pub(crate) fn hover_fill(ui: &Ui, rect: Rect, resp: &Response, t: &Theme, radius: u8) {
    let r = t.round(radius as f32, rect.height());
    if resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, r, t.pressed);
    } else if resp.hovered() {
        gloss_fill(ui.painter(), rect, r, t.hover, t);
    }
}

/// Fills `rect` with `color` and lays the glossy [`sheen`] over it.
pub(crate) fn gloss_fill(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    color: Color32,
    t: &Theme,
) {
    painter.rect_filled(rect, radius, color);
    sheen(painter, rect, radius, t, 1.0, true);
}

/// Glass-like gloss: a soft light that fades out from the top edge to below the middle, a faint
/// shade toward the bottom, and a thin bright rim along the top. Scaled by the Gloss setting
/// (`t.gloss`) and `weight`; nothing is painted when gloss is off. Without `shade` the bottom
/// stays untouched (for shapes that join a surface below, like the active tab).
pub(crate) fn sheen(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    t: &Theme,
    weight: f32,
    shade_bottom: bool,
) {
    for s in sheen_shapes(rect, radius, t, weight, shade_bottom) {
        painter.add(s);
    }
}

/// The shapes [`sheen`] paints; empty when gloss is off.
pub(super) fn sheen_shapes(
    rect: Rect,
    radius: f32,
    t: &Theme,
    weight: f32,
    shade_bottom: bool,
) -> Vec<egui::Shape> {
    let k = t.gloss * weight;
    if k <= 0.0 || rect.height() < 4.0 {
        return Vec::new();
    }
    let (light, shade) = if t.dark { (0.13, 0.10) } else { (0.75, 0.035) };
    let mut points = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut points,
        egui::epaint::RoundedRect::new(rect, radius),
    );
    let mut path = egui::epaint::tessellator::Path::default();
    path.add_line_loop(&points);
    let mut mesh = egui::Mesh::default();
    path.fill(1.0, Color32::WHITE, &mut mesh);
    for v in &mut mesh.vertices {
        // Vertex color is premultiplied white with the feathering alpha.
        let edge = v.color.a() as f32 / 255.0;
        let y = ((v.pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let lit = light * k * (1.0 - y / 0.6).max(0.0).powf(1.6);
        let dark = if shade_bottom {
            shade * k * ((y - 0.55) / 0.45).max(0.0)
        } else {
            0.0
        };
        v.color = if lit > 0.0 {
            Color32::from_white_alpha((lit * edge * 255.0) as u8)
        } else {
            Color32::from_black_alpha((dark * edge * 255.0) as u8)
        };
    }
    let rim = Color32::from_white_alpha(((if t.dark { 0.10 } else { 0.6 }) * k * 255.0) as u8);
    let inset = radius.min(rect.width() / 2.0);
    vec![
        egui::Shape::mesh(mesh),
        egui::Shape::hline(
            rect.left() + inset..=rect.right() - inset,
            rect.top() + 0.5,
            Stroke::new(1.0, rim),
        ),
    ]
}

/// Fallback artwork for files before (or without) the shell's icon: a small page with the
/// extension, tinted by file category.
pub fn paint_file_badge(ui: &Ui, rect: Rect, ext: &str, t: &Theme) {
    let color = file_type_color(ext, t);
    let h = rect.height() * 0.92;
    let page = Rect::from_center_size(rect.center(), Vec2::new(h * 0.76, h));
    let fold = (h * 0.26).round();
    let (l, r, top, b) = (page.left(), page.right(), page.top(), page.bottom());
    let outline = vec![
        Pos2::new(l, top),
        Pos2::new(r - fold, top),
        Pos2::new(r, top + fold),
        Pos2::new(r, b),
        Pos2::new(l, b),
    ];
    let paper = if t.dark {
        hex(0x2b2f36)
    } else {
        Color32::WHITE
    };
    let edge = if t.dark { hex(0x5a606a) } else { hex(0xb9bec6) };
    ui.painter().add(egui::Shape::convex_polygon(
        outline,
        paper,
        Stroke::new(1.0, edge),
    ));
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(r - fold, top),
            Pos2::new(r - fold, top + fold),
            Pos2::new(r, top + fold),
        ],
        edge.gamma_multiply(0.45),
        Stroke::new(1.0, edge),
    ));
    let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
    if !label.is_empty() {
        let fit = page.width() * 0.86 / (label.chars().count() as f32 * 0.66);
        let size = (rect.height() * 0.26).min(fit).clamp(6.0, 15.0);
        ui.painter().text(
            page.center() + Vec2::new(0.0, h * 0.1),
            Align2::CENTER_CENTER,
            label,
            FontId::new(size, fonts::semibold()),
            color,
        );
    } else {
        paint_glyph(
            ui,
            page.center(),
            glyph::DOCUMENT,
            rect.height() * 0.5,
            color,
        );
    }
}

/// Fallback folder artwork: the filled MDL2 folder in the theme's folder color.
pub fn paint_folder(ui: &Ui, rect: Rect, t: &Theme) {
    let w = rect.height().min(rect.width()) * 0.98;
    let h = w * 0.78;
    let r = Rect::from_center_size(rect.center(), Vec2::new(w, h));
    let rad = (w * 0.08).clamp(1.5, 4.0);
    let back = t.folder.gamma_multiply(if t.dark { 0.7 } else { 0.82 });
    let back = Color32::from_rgb(back.r(), back.g(), back.b());
    // Back sheet with the tab.
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    // Front sheet.
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, t.folder);
}
