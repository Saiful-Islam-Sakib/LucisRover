//! Reusable sidebar rows, headings and drive-capacity bars.

use crate::fonts;
use crate::theme::{Theme, galley, gloss_fill, glyph, hover_fill, paint_glyph, paint_text};
use egui::{FontId, Id, Pos2, Rect, Response, Sense, Ui, Vec2};

/// A sidebar row: icon, label, optional right-aligned badge; the active row gets the accent bar.
pub fn side_item(ui: &mut Ui, g: char, label: &str, active: bool, badge: Option<&str>) -> Response {
    let t = Theme::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), t.side_row), Sense::click());
    let painter = ui.painter();
    if t.liquid.is_some() && active {
        gloss_fill(painter, rect, 10.0, t.selected, &t);
    } else if active {
        gloss_fill(painter, rect, 5.0, t.accent_soft, &t);
        let bar = Rect::from_center_size(
            Pos2::new(rect.left() + 1.5, rect.center().y),
            Vec2::new(3.0, 17.0),
        );
        painter.rect_filled(bar, 2, t.accent);
    } else if t.liquid.is_some() {
        hover_fill(ui, rect, &resp, &t, 10);
    } else {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let (fg, ic) = if active {
        (t.accent, t.accent)
    } else {
        (t.text, t.muted)
    };
    paint_glyph(
        ui,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        g,
        16.0,
        ic,
    );
    let mut right = rect.right() - 10.0;
    if let Some(b) = badge {
        let bg = galley(ui, b, FontId::proportional(t.small() - 0.5), t.muted, 90.0);
        right -= bg.size().x;
        let pos = Pos2::new(right, rect.center().y - bg.size().y / 2.0);
        ui.painter().galley(pos, bg, t.muted);
        right -= 8.0;
    }
    let text_rect = Rect::from_x_y_ranges(rect.left() + 40.0..=right, rect.y_range());
    let elided = paint_text(
        ui,
        text_rect,
        label,
        FontId::proportional(t.font - 0.5),
        fg,
        false,
    );
    if elided {
        resp.on_hover_text(label)
    } else {
        resp
    }
}

/// A collapsible sidebar section heading; returns whether the section is open.
pub fn side_heading(ui: &mut Ui, label: &str) -> bool {
    let t = Theme::get(ui.ctx());
    let id = Id::unique(("side-heading", label));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    ui.add_space(14.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    let color = if resp.hovered() { t.text } else { t.muted };
    paint_text(
        ui,
        Rect::from_x_y_ranges(rect.left() + 12.0..=rect.right() - 30.0, rect.y_range()),
        label,
        FontId::new(t.small(), fonts::semibold()),
        color,
        false,
    );
    paint_glyph(
        ui,
        Pos2::new(rect.right() - 16.0, rect.center().y),
        if open {
            glyph::CHEVRON_DOWN
        } else {
            glyph::CHEVRON_RIGHT
        },
        9.0,
        t.faint,
    );
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    ui.add_space(2.0);
    open
}

/// A 3 px capacity bar like the mockup's drive rows.
pub fn capacity_bar(ui: &mut Ui, used: f32, indent: f32) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 7.0), Sense::hover());
    let bar = Rect::from_x_y_ranges(
        rect.left() + indent..=rect.right() - 12.0,
        rect.center().y - 1.5..=rect.center().y + 1.5,
    );
    ui.painter().rect_filled(bar, 2, t.line);
    let mut fill = bar;
    fill.set_width(bar.width() * used.clamp(0.0, 1.0));
    let color = if used > 0.9 {
        t.danger
    } else {
        t.muted.gamma_multiply(0.8)
    };
    ui.painter().rect_filled(fill, 2, color);
}
