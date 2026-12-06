use eframe::egui::{Color32, Sense, Stroke, Ui, Vec2};

use crate::theme::Theme;

pub(crate) fn swatch(
    ui: &mut Ui,
    t: &Theme,
    c: Option<[u8; 3]>,
    label: &str,
    value: &mut Option<[u8; 3]>,
) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let center = rect.center();
    let selected = *value == c;
    if selected {
        ui.painter()
            .circle_stroke(center, 12.5, Stroke::new(2.0, t.accent));
    }
    match c {
        Some([r, g, b]) => {
            ui.painter()
                .circle_filled(center, 9.0, Color32::from_rgb(r, g, b));
        }
        None => {
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.5, t.muted));
            ui.painter().line_segment(
                [center + Vec2::new(-5.0, 5.0), center + Vec2::new(5.0, -5.0)],
                Stroke::new(1.5, t.muted),
            );
        }
    }
    if resp.on_hover_text(label).clicked() {
        *value = c;
    }
}
