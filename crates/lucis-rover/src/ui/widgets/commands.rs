//! Command buttons, dividers and glass command groups.

use crate::theme::{Theme, galley, glass_shapes, gloss_fill, glyph, hover_fill, paint_glyph};
use egui::{FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

/// Paints a glass pill behind a horizontal group laid out later (left-to-right or
/// right-to-left): reserve a slot with [`GlassSlot::begin`], add the widgets, then call
/// [`GlassSlot::end_pill`]. Does nothing in the classic look.
pub(crate) struct GlassSlot {
    pub(super) idx: egui::layers::ShapeIdx,
    pub(super) edge: f32,
    pub(super) pad: f32,
}

impl GlassSlot {
    pub(crate) fn begin(ui: &mut Ui) -> Self {
        let liquid = Theme::get(ui.ctx()).liquid.is_some();
        let idx = ui.painter().add(egui::Shape::Noop);
        let edge = if rtl(ui) {
            ui.cursor().right()
        } else {
            ui.cursor().left()
        };
        let pad = if liquid { 3.0 } else { 0.0 };
        ui.add_space(pad);
        Self { idx, edge, pad }
    }

    /// Ends the group at the cursor and paints a pill of height `h` behind it.
    pub(crate) fn end_pill(&self, ui: &mut Ui, h: f32, weight: f32) -> Rect {
        let t = Theme::get(ui.ctx());
        ui.add_space(self.pad);
        let gap = ui.spacing().item_spacing.x;
        let (a, b) = if rtl(ui) {
            (ui.cursor().right() + gap, self.edge)
        } else {
            (self.edge, ui.cursor().left() - gap)
        };
        let y = ui.max_rect().center().y;
        let rect = Rect::from_x_y_ranges(a..=b, y - h / 2.0..=y + h / 2.0);
        ui.painter().set(
            self.idx,
            egui::Shape::Vec(glass_shapes(rect, t.card_radius().min(h / 2.0), &t, weight)),
        );
        rect
    }
}

pub(super) fn rtl(ui: &Ui) -> bool {
    ui.layout().main_dir() == egui::Direction::RightToLeft
}

/// Separates command groups: a divider in the classic look; with Liquid Glass, ends the
/// current pill and starts the next one.
pub(crate) fn group_break(ui: &mut Ui, slot: &mut GlassSlot, h: f32) {
    if Theme::get(ui.ctx()).liquid.is_some() {
        slot.end_pill(ui, h, 1.1);
        ui.add_space(4.0);
        *slot = GlassSlot::begin(ui);
    } else {
        vsep(ui);
    }
}

/// For click areas drawn by hand: tells assistive technology the area is a button with this
/// name, instead of an unnamed custom element.
pub(crate) trait ButtonRole {
    fn button_role(self, name: impl Into<String>) -> Self;
}

impl ButtonRole for Response {
    fn button_role(self, name: impl Into<String>) -> Self {
        let name = name.into();
        let enabled = self.enabled();
        self.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
        self.accessible_name(name)
    }
}

/// A 32 × 32 borderless icon button (navigation row, command strip).
pub fn icon_button(ui: &mut Ui, g: char, enabled: bool) -> Response {
    icon_button_sized(ui, g, enabled, 32.0, 16.0)
}

pub fn icon_button_sized(ui: &mut Ui, g: char, enabled: bool, side: f32, size: f32) -> Response {
    let t = Theme::get(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), sense);
    if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let color = if enabled {
        t.text
    } else {
        t.faint.gamma_multiply(0.6)
    };
    paint_glyph(ui, rect.center(), g, size, color);
    // Reported to assistive technology as a button; callers add the name.
    resp.widget_info(|| egui::WidgetInfo::new(egui::Role::Button));
    resp
}

/// A borderless command with an optional icon, label and drop-down chevron.
pub fn command_button(
    ui: &mut Ui,
    g: Option<char>,
    label: &str,
    chevron: bool,
    on: bool,
    enabled: bool,
) -> Response {
    let t = Theme::get(ui.ctx());
    let font = FontId::proportional(t.label());
    let text_color = if !enabled {
        t.faint.gamma_multiply(0.6)
    } else if on {
        t.accent
    } else {
        t.text
    };
    let lab = galley(ui, label, font, text_color, f32::INFINITY);
    let w = command_width(lab.size().x, !label.is_empty(), g.is_some(), chevron);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 31.0), sense);
    if on {
        gloss_fill(ui.painter(), rect, t.round(5.0, 31.0), t.accent_soft, &t);
    } else if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let mut x = rect.left() + 10.0;
    if let Some(g) = g {
        paint_glyph(ui, Pos2::new(x + 8.0, rect.center().y), g, 15.0, text_color);
        x += 16.0 + 7.0;
    }
    let y = rect.center().y - lab.size().y / 2.0;
    let lw = lab.size().x;
    ui.painter().galley(Pos2::new(x, y), lab, text_color);
    if chevron {
        paint_glyph(
            ui,
            Pos2::new(x + lw + 11.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.muted,
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    resp
}

/// The width [`command_button`] allocates for this icon, label and chevron, so a layout can
/// decide what fits before adding the buttons.
pub fn command_button_width(ui: &Ui, has_glyph: bool, label: &str, chevron: bool) -> f32 {
    let t = Theme::get(ui.ctx());
    let label_width = galley(
        ui,
        label,
        FontId::proportional(t.label()),
        t.text,
        f32::INFINITY,
    )
    .size()
    .x;
    command_width(label_width, !label.is_empty(), has_glyph, chevron)
}

fn command_width(label_width: f32, has_label: bool, has_glyph: bool, chevron: bool) -> f32 {
    let mut w = 20.0 + label_width;
    if has_glyph {
        w += 16.0 + if has_label { 7.0 } else { 0.0 };
    }
    if chevron {
        w += 15.0;
    }
    w
}

/// The width a [`group_break`] adds between two command groups, beyond item spacing.
pub(crate) fn group_break_width(ui: &Ui) -> f32 {
    if Theme::get(ui.ctx()).liquid.is_some() {
        // End padding, the gap and the next group's start padding.
        3.0 + 4.0 + 3.0
    } else {
        15.0
    }
}

/// A thin vertical divider between command groups.
pub fn vsep(ui: &mut Ui) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(15.0, 19.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, t.line));
}
