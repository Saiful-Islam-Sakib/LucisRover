//! Progress: a thin bar (filled to the fraction, or a sliding segment when the total is
//! unknown) and a small ring for buttons and tight status rows. Both hold still when Windows'
//! "Animation effects" is off, and work that finishes within half a second shows nothing.

use crate::theme::Theme;
use eframe::egui::{self, Color32, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2};
use std::sync::OnceLock;

/// How long work runs before its indicator appears, so quick work doesn't flash.
const DELAY: f64 = 0.5;

fn motion() -> bool {
    // shortcut: read once per run; a change to Windows' setting applies after a restart.
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(lucis_rover_platform::system_info::animations_enabled)
}

/// True once the indicator `id` has been shown on consecutive frames for [`DELAY`].
fn due(ui: &Ui, id: egui::Id) -> bool {
    let (now, frame) = (ui.input(|i| i.time), ui.ctx().cumulative_frame_nr());
    let start = ui.data_mut(|d| {
        let (start, last) = d.get_temp::<(f64, u64)>(id).unwrap_or((now, frame));
        let start = if frame > last + 1 { now } else { start };
        d.insert_temp(id, (start, frame));
        start
    });
    let ready = now - start >= DELAY;
    if !ready {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(DELAY));
    }
    ready
}

/// A 4 px bar across the available width: `Some(fraction)` fills it, `None` slides a segment.
pub(crate) fn progress_bar(ui: &mut Ui, fraction: Option<f32>) {
    let t = Theme::get(ui.ctx());
    let h = if t.text == Color32::WHITE || t.text == Color32::BLACK {
        6.0
    } else {
        4.0
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    let id = ui.scope_id().with(("progress", rect.left_top().x as i32));
    if fraction.is_none() && !due(ui, id) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect, h / 2.0, t.stroke);
    let fill = match fraction {
        Some(f) => {
            let mut r = rect;
            r.set_width(rect.width() * f.clamp(0.0, 1.0));
            r
        }
        None => {
            let w = rect.width() * 0.3;
            let x = if motion() {
                ui.ctx().request_repaint();
                // Eased sweep from just off the left edge to just off the right, every 1.6 s.
                let k = (ui.input(|i| i.time) / 1.6).fract() as f32;
                let e = k * k * (3.0 - 2.0 * k);
                rect.left() - w + (rect.width() + w) * e
            } else {
                rect.center().x - w / 2.0
            };
            Rect::from_x_y_ranges(
                x.max(rect.left())..=(x + w).min(rect.right()),
                rect.y_range(),
            )
        }
    };
    if fill.width() > 0.0 {
        p.rect_filled(fill, h / 2.0, t.accent);
    }
}

/// Grey stand-in rows (icon, name, date, size) while a list loads, after the same delay as
/// the bars, under a small `label` that also names the wait for screen readers.
pub(crate) fn placeholder_rows(ui: &mut Ui, label: &str) {
    if !due(ui, ui.scope_id().with("placeholder-rows")) {
        return;
    }
    let t = Theme::get(ui.ctx());
    ui.add_space(6.0);
    ui.label(RichText::new(label).small().color(t.muted));
    let row = (t.font + 14.0).round();
    let width = ui.available_width();
    let rows = ((ui.available_height() / row) as usize).clamp(3, 14);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, row * rows as f32), Sense::hover());
    let p = ui.painter();
    let bar = (t.font * 0.6).round();
    for i in 0..rows {
        let y = rect.top() + row * (i as f32 + 0.5);
        let block =
            |x: f32, w: f32, h: f32| Rect::from_center_size(pos2(x + w / 2.0, y), Vec2::new(w, h));
        // Name lengths vary like real names so the stand-in reads as a list, not a grid.
        let name = width * [0.34, 0.22, 0.4, 0.28, 0.18, 0.31][i % 6];
        p.rect_filled(block(rect.left() + 12.0, 16.0, 16.0), 3.0, t.line);
        p.rect_filled(block(rect.left() + 40.0, name, bar), bar / 2.0, t.line);
        if width > 420.0 {
            p.rect_filled(
                block(rect.left() + width * 0.5, width * 0.16, bar),
                bar / 2.0,
                t.line,
            );
            p.rect_filled(
                block(rect.right() - width * 0.1, width * 0.07, bar),
                bar / 2.0,
                t.line,
            );
        }
    }
}

/// A label above a [`progress_bar`] and an optional detail line below (counts, time left).
pub(crate) fn progress_row(ui: &mut Ui, label: &str, fraction: Option<f32>, detail: &str) {
    let t = Theme::get(ui.ctx());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.label(RichText::new(label).color(t.text));
        progress_bar(ui, fraction);
        if !detail.is_empty() {
            ui.label(RichText::new(detail).small().color(t.muted));
        }
    });
}

/// 0 to 1: how far the busy indicator `id` has faded in. `after` is how long until it should
/// show (`None` while nothing runs). It fades over 150 ms, or at once when Windows' "Animation
/// effects" is off.
pub(crate) fn busy_fade(ui: &Ui, id: egui::Id, after: Option<std::time::Duration>) -> f32 {
    let on = match after {
        Some(wait) if !wait.is_zero() => {
            ui.ctx().request_repaint_after(wait);
            false
        }
        Some(_) => true,
        None => false,
    };
    let time = if motion() { 0.15 } else { 0.0 };
    ui.ctx().animate_bool_with_time(id, on, time)
}

/// A small ring for buttons and tight status rows, sized `size` px.
pub(crate) fn busy_ring(ui: &mut Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_ring(ui, rect);
    resp
}

/// Paints a [`busy_ring`] into `rect` (for icons placed with `ui.put`).
pub(crate) fn paint_ring(ui: &Ui, rect: Rect) {
    let t = Theme::get(ui.ctx());
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0 - 1.5;
    let w = (r / 4.0).clamp(1.5, 3.0);
    let p = ui.painter();
    p.circle_stroke(c, r, Stroke::new(w, t.stroke));
    let start = if motion() {
        ui.ctx().request_repaint();
        (ui.input(|i| i.time) * std::f64::consts::TAU / 1.2) as f32
    } else {
        -std::f32::consts::FRAC_PI_2
    };
    let pts: Vec<_> = (0..=16)
        .map(|i| {
            let a = start + i as f32 / 16.0 * std::f32::consts::FRAC_PI_2 * 1.3;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(w, t.accent)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_progress_waits_half_a_second_before_it_shows() {
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        for time in [0.0, 0.2, 0.6] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| progress_bar(ui, None));
            out.textures_delta.clear();
            shown.push(!out.shapes.is_empty());
        }
        assert_eq!(shown, [false, false, true]);
    }

    #[test]
    fn placeholder_rows_wait_like_the_bar() {
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        for time in [0.0, 0.6] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| placeholder_rows(ui, "Loading"));
            out.textures_delta.clear();
            shown.push(!out.shapes.is_empty());
        }
        assert_eq!(shown, [false, true]);
    }

    #[test]
    fn known_progress_shows_at_once() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| progress_bar(ui, Some(0.4)));
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}
