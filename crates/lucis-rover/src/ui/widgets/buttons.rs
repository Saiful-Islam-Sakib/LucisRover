use eframe::egui::{
    self, Align, Color32, FontId, Layout, Pos2, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::{
    fonts,
    theme::{self, Theme, glyph, space},
};

use super::field_fill;

pub(crate) fn primary_button(ui: &mut Ui, t: &Theme, g: char, label: &str) -> Response {
    filled_button(ui, t, t.accent, g, label)
}

/// The main action of a dialog when it destroys data (Delete permanently, Force disconnect).
pub(crate) fn danger_button(ui: &mut Ui, t: &Theme, g: char, label: &str) -> Response {
    filled_button(ui, t, t.danger, g, label)
}

/// A dialog's button row: `space::XL` above it, right-aligned. Add Cancel first so it lands at
/// the far right, then the main action, then any others. A long row wraps.
pub(crate) fn dialog_buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(space::XL);
    let row = Layout::right_to_left(Align::Center).with_main_wrap(true);
    ui.with_layout(row, |ui| {
        ui.spacing_mut().item_spacing.y = space::S;
        ui.spacing_mut().item_spacing.x = space::S;
        add(ui)
    })
    .inner
}

/// The keyboard focus ring: accent, 2 points wide, 2 points outside the button, so it shows
/// beside any fill (egui gives buttons focus only from the keyboard or code, not a click).
fn focus_ring(ui: &Ui, rect: egui::Rect, resp: &Response, t: &Theme) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            10,
            Stroke::new(2.0, t.accent),
            StrokeKind::Outside,
        );
    }
}

fn filled_button(ui: &mut Ui, t: &Theme, base: Color32, g: char, label: &str) -> Response {
    let font = FontId::new(t.label(), fonts::semibold());
    let fg = t.on_fill(base);
    let lab = theme::galley(ui, label, font, fg, f32::INFINITY);
    let size = Vec2::new(lab.size().x + 52.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    // Painted by hand, so name it for screen readers and UI Automation.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = if resp.is_pointer_button_down_on() {
        theme::mix(base, Color32::BLACK, 0.15)
    } else if resp.hovered() {
        theme::mix(base, Color32::WHITE, 0.08)
    } else {
        base
    };
    ui.painter().rect_filled(rect, 8, fill);
    theme::sheen(ui.painter(), rect, 8.0, t, 1.6, true);
    focus_ring(ui, rect, &resp, t);
    theme::paint_glyph(
        ui,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        g,
        12.0,
        fg,
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - lab.size().y / 2.0),
        lab,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn ghost_button(
    ui: &mut Ui,
    t: &Theme,
    g: Option<char>,
    label: &str,
    chevron: bool,
) -> Response {
    let font = FontId::proportional(t.label());
    let fg = if ui.is_enabled() { t.text } else { t.faint };
    let lab = theme::galley(ui, label, font, fg, f32::INFINITY);
    let mut w = lab.size().x + 24.0;
    if g.is_some() {
        w += 20.0;
    }
    if chevron {
        w += 14.0;
    }
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = if resp.hovered() {
        t.hover
    } else {
        field_fill(t)
    };
    theme::gloss_fill(ui.painter(), rect, 8.0, fill, t);
    ui.painter()
        .rect_stroke(rect, 8, Stroke::new(1.0, t.line), StrokeKind::Inside);
    focus_ring(ui, rect, &resp, t);
    let mut x = rect.left() + 12.0;
    if let Some(g) = g {
        theme::paint_glyph(ui, Pos2::new(x + 7.0, rect.center().y), g, 13.0, t.muted);
        x += 20.0;
    }
    let lw = lab.size().x;
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - lab.size().y / 2.0), lab, fg);
    if chevron {
        theme::paint_glyph(
            ui,
            Pos2::new(x + lw + 10.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.muted,
        );
    }
    resp
}

/// A standard egui button led by an icon. The icon is painted, not text, so assistive
/// technology names the button by its label alone.
pub(crate) fn icon_text<'a>(g: char, label: &str) -> egui::Button<'a> {
    let icon = egui::Atom::paint(Vec2::splat(14.0), move |ui, a| {
        theme::paint_glyph(ui, a.rect.center(), g, 12.0, a.fallback_text_color);
    });
    // A button reads as one action: keep its label on one line.
    egui::Button::new((icon, label.to_owned())).wrap_mode(egui::TextWrapMode::Extend)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a ghost and a primary button twice, focusing one of them (or neither) in the first
    /// frame; counts the focus rings in the second.
    fn rings(focus: Option<usize>) -> usize {
        let ctx = egui::Context::default();
        let mut rings = 0;
        for frame in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                let t = Theme::get(ui.ctx());
                let buttons = [
                    ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false),
                    primary_button(ui, &t, glyph::DELETE, "Delete"),
                ];
                if frame == 0
                    && let Some(i) = focus
                {
                    buttons[i].request_focus();
                }
            });
            output.textures_delta.clear();
            if frame == 1 {
                let accent = Theme::get(&ctx).accent;
                rings = output
                    .shapes
                    .iter()
                    .filter(|s| {
                        matches!(&s.shape, egui::Shape::Rect(r)
                            if r.stroke.width == 2.0 && r.stroke.color == accent)
                    })
                    .count();
            }
        }
        rings
    }

    #[test]
    fn only_the_focused_button_has_a_ring() {
        assert_eq!(rings(None), 0);
        assert_eq!(rings(Some(0)), 1);
        assert_eq!(rings(Some(1)), 1);
    }
}
