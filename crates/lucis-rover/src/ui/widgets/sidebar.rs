//! Reusable sidebar rows, headings and drive-capacity bars.

use super::ButtonRole;
use crate::fonts;
use crate::theme::{Theme, galley, gloss_fill, glyph, hover_fill, paint_glyph, paint_text};
use egui::{FontId, Id, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

/// Content width of the collapsed sidebar: one icon column, centred where expanded rows put a
/// top-level icon (so dots painted beside a row's icon, such as tag colours, still line up).
pub const RAIL_W: f32 = 56.0;

fn rail_id() -> Id {
    Id::unique("sidebar-rail")
}

fn rail_tip_id() -> Id {
    Id::unique("sidebar-rail-tip")
}

/// Set while the collapsed sidebar draws: `side_item`, `side_heading` and `navtree::tree_row`
/// then draw their icon-only rail form, with the label as tooltip and accessible name.
/// Turning it off shows the hovered row's label, unless the caller gave the row its own tooltip.
pub fn set_rail(ctx: &egui::Context, on: bool) {
    let pending = ctx.data_mut(|d| {
        let tip = d.get_temp::<(Response, String)>(rail_tip_id());
        d.remove::<(Response, String)>(rail_tip_id());
        tip
    });
    if !on
        && let Some((resp, label)) = pending
        && egui::Tooltip::next_tooltip_id(ctx, resp.id) == egui::Tooltip::tooltip_id(resp.id, 0)
    {
        resp.on_hover_text(label);
    }
    ctx.data_mut(|d| d.insert_temp(rail_id(), on));
}

/// A rail row's label tooltip waits until the sidebar is drawn, so one with its own tooltip
/// shows a single one.
pub(crate) fn rail_tip(resp: &Response, label: &str) {
    if resp.hovered() {
        resp.ctx
            .data_mut(|d| d.insert_temp(rail_tip_id(), (resp.clone(), label.to_owned())));
    }
}

pub fn rail(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(rail_id())).unwrap_or(false)
}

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
    if rail(ui.ctx()) {
        paint_glyph(ui, rect.center(), g, 16.0, ic);
        rail_tip(&resp, label);
        return resp.button_role(label);
    }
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
    side_heading_with(ui, label, None).0
}

/// [`side_heading`] with an optional trailing action: an icon button (glyph, tooltip) shown
/// beside the chevron while the heading is hovered or the button has keyboard focus.
/// Returns (section open, action clicked).
pub fn side_heading_with(ui: &mut Ui, label: &str, action: Option<(char, &str)>) -> (bool, bool) {
    let t = Theme::get(ui.ctx());
    if rail(ui.ctx()) {
        // Collapsed: a short divider instead of the heading; every section shows.
        ui.add_space(6.0);
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            rect.left() + 12.0..=rect.right() - 12.0,
            rect.center().y,
            Stroke::new(1.0, t.line),
        );
        ui.add_space(6.0);
        return (true, false);
    }
    let id = Id::unique(("side-heading", label));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    ui.add_space(14.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    let mut acted = false;
    if let Some((g, tip)) = action {
        let at = Rect::from_center_size(
            Pos2::new(rect.right() - 38.0, rect.center().y),
            Vec2::splat(20.0),
        );
        let b = ui.interact(at, id.with("action"), Sense::click());
        if ui.rect_contains_pointer(rect) || b.has_focus() {
            hover_fill(ui, at, &b, &t, 4);
            let c = if b.hovered() { t.text } else { t.muted };
            paint_glyph(ui, at.center(), g, 12.0, c);
        }
        acted = b.on_hover_text(tip).button_role(tip).clicked();
    }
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
    (open, acted)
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
