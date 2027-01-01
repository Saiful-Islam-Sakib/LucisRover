use std::sync::Arc;

use eframe::egui::{self, Align, Galley, Layout, RichText, Ui};

use crate::theme::Theme;

pub(crate) fn grid_row(ui: &mut Ui, t: &Theme, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(label).color(t.muted));
    ui.horizontal_wrapped(value);
    ui.end_row();
}

pub(crate) fn setting_row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui),
) {
    setting_row_as(ui, t, title, desc, false, control);
}

/// [`setting_row`] with the control on its own line under the text, left-aligned and wrapping:
/// for controls too wide to share the line (a row of colour swatches).
pub(crate) fn setting_row_below(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui),
) {
    setting_row_as(ui, t, title, desc, true, control);
}

fn setting_row_as(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    below: bool,
    control: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius() as u8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if below {
                let w = ui.available_width();
                let body = egui::TextStyle::Body.resolve(ui.style());
                trimmed_label(ui, title, body, t.text, w, 1);
                if !desc.is_empty() {
                    let small = egui::FontId::proportional(t.small());
                    trimmed_label(ui, desc, small, t.muted, w, 2);
                }
                ui.add_space(crate::theme::space::S);
                ui.horizontal_wrapped(control);
                return;
            }
            // The text stops before the control, measured last frame (controls vary from a
            // switch to a row of swatches), and is trimmed rather than run under it.
            let id = ui.scope_id().with(("setting-control", title));
            let control_w = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(200.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let w = (ui.available_width() - control_w - 16.0).max(60.0);
                    ui.set_max_width(w);
                    let body = egui::TextStyle::Body.resolve(ui.style());
                    trimmed_label(ui, title, body, t.text, w, 1);
                    if !desc.is_empty() {
                        let small = egui::FontId::proportional(t.small());
                        trimmed_label(ui, desc, small, t.muted, w, 2);
                    }
                });
                let used = ui
                    .with_layout(Layout::right_to_left(Align::Center), |ui| {
                        control(ui);
                        ui.min_rect().width()
                    })
                    .inner;
                if (used - control_w).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(id, used));
                    ui.ctx().request_repaint();
                }
            });
        });
}

/// `text` laid out in at most `rows` lines of `width`, ending in "…" when it doesn't fit.
pub(crate) fn trimmed(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: rows,
        break_anywhere: false,
        overflow_character: Some('\u{2026}'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A [`trimmed`] label; hovering it shows the whole text when it was cut short.
fn trimmed_label(
    ui: &mut Ui,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    width: f32,
    rows: usize,
) -> egui::Response {
    let galley = trimmed(ui, text, font, color, width, rows);
    let elided = galley.elided;
    let resp = ui.add(egui::Label::new(galley).show_tooltip_when_elided(false));
    if elided {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Rect, Vec2};

    #[test]
    fn long_setting_text_stops_before_the_control_and_is_trimmed() {
        let ctx = egui::Context::default();
        let desc = "A description long enough to need far more than two lines at this width, \
                    so it has to end in an ellipsis instead of running under the control";
        let mut control_left = 0.0;
        let mut elided = false;
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 300.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let t = Theme::get(ui.ctx());
                setting_row(ui, &t, "Wallpaper", desc, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(320.0, 40.0), egui::Sense::hover());
                    control_left = rect.left();
                });
                let small = egui::FontId::proportional(t.small());
                elided = trimmed(ui, desc, small, t.muted, 120.0, 2).elided;
            });
            output.textures_delta.clear();
        }
        assert!(elided, "a long description is trimmed");
        let short = ctx.fonts_mut(|f| {
            f.layout_job(egui::text::LayoutJob::simple(
                "Short".into(),
                egui::FontId::proportional(12.0),
                egui::Color32::WHITE,
                120.0,
            ))
        });
        assert!(!short.elided, "text that fits is left whole");
        // The text column is narrower than the space left of the control.
        let w = 500.0 - 2.0 * 14.0 - 8.0 - 320.0 - 16.0;
        assert!(
            control_left > w,
            "control at {control_left}, text up to {w}"
        );
    }
}
