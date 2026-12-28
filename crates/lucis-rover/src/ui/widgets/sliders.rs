use std::ops::RangeInclusive;

use eframe::egui::{self, Align2, FontId, Key, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
use egui::emath::Numeric;

use crate::theme::Theme;

const TRACK: f32 = 140.0;
const VALUE: f32 = 64.0;

/// A Windows 11 style slider: a thin track filled with the accent up to a round thumb, and the
/// value as text on the right. Arrow keys step by one, Page Up/Down by a tenth.
pub(crate) fn slider<T: Numeric>(
    ui: &mut Ui,
    t: &Theme,
    value: &mut T,
    range: RangeInclusive<T>,
    text: impl Fn(T) -> String,
) -> Response {
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let (rect, mut resp) = ui.allocate_exact_size(
        Vec2::new(TRACK + 12.0 + VALUE, 24.0),
        Sense::click_and_drag(),
    );
    let track = Rect::from_min_size(
        Pos2::new(rect.left() + 8.0, rect.center().y - 2.0),
        Vec2::new(TRACK - 16.0, 4.0),
    );
    if resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    let mut v = value.to_f64().clamp(lo, hi);
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.dragged() || resp.clicked())
    {
        v = lo + (hi - lo) * f64::from(((p.x - track.left()) / track.width()).clamp(0.0, 1.0));
    }
    if resp.has_focus() {
        let step = if T::INTEGRAL { 1.0 } else { (hi - lo) / 100.0 };
        let page = ((hi - lo) / 10.0).max(step);
        ui.input(|i| {
            for (key, delta) in [
                (Key::ArrowLeft, -step),
                (Key::ArrowDown, -step),
                (Key::ArrowRight, step),
                (Key::ArrowUp, step),
                (Key::PageDown, -page),
                (Key::PageUp, page),
            ] {
                if i.key_pressed(key) {
                    v += delta;
                }
            }
            if i.key_pressed(Key::Home) {
                v = lo;
            }
            if i.key_pressed(Key::End) {
                v = hi;
            }
        });
    }
    let v = if T::INTEGRAL { v.round() } else { v }.clamp(lo, hi);
    if v != value.to_f64() {
        *value = T::from_f64(v);
        resp.mark_changed();
    }

    let k = if hi > lo {
        ((v - lo) / (hi - lo)) as f32
    } else {
        0.0
    };
    let x = egui::lerp(track.left()..=track.right(), k);
    let painter = ui.painter();
    painter.rect_filled(track, 2.0, t.line);
    painter.rect_filled(
        Rect::from_min_max(track.min, Pos2::new(x, track.max.y)),
        2.0,
        t.accent,
    );
    let centre = Pos2::new(x, track.center().y);
    painter.circle(centre, 9.0, t.surface, Stroke::new(1.0, t.line));
    let active = resp.hovered() || resp.dragged() || resp.has_focus();
    let dot = if resp.dragged() {
        5.0
    } else if active {
        6.5
    } else {
        5.5
    };
    painter.circle_filled(centre, dot, t.accent);
    if resp.has_focus() {
        painter.circle_stroke(centre, 11.0, Stroke::new(1.5, t.text));
    }
    let shown = text(T::from_f64(v));
    painter.text(
        Pos2::new(track.right() + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        &shown,
        FontId::proportional(t.font),
        t.text,
    );
    resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), v, &shown));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, RawInput};

    fn press(ctx: &egui::Context, value: &mut u8, key: Option<Key>) {
        let events = key.map_or_else(Vec::new, |key| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]
        });
        let mut output = ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                let t = Theme::get(ui.ctx());
                let resp = slider(ui, &t, value, 1..=10, |v| v.to_string());
                resp.request_focus();
            },
        );
        output.textures_delta.clear();
    }

    #[test]
    fn keys_step_the_value_and_stay_in_range() {
        let ctx = egui::Context::default();
        let mut value = 9;
        press(&ctx, &mut value, None);
        press(&ctx, &mut value, Some(Key::ArrowRight));
        assert_eq!(value, 10);
        press(&ctx, &mut value, Some(Key::ArrowRight));
        assert_eq!(value, 10, "clamped to the top");
        press(&ctx, &mut value, Some(Key::Home));
        assert_eq!(value, 1);
        press(&ctx, &mut value, Some(Key::PageUp));
        assert_eq!(value, 2, "a tenth of 1..=10, rounded");
    }
}
