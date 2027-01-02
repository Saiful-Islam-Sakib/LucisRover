//! Settings widgets.

use super::state::{filter_section, filtering, matching_heading};
use crate::fonts;
use crate::theme::Theme;
use crate::ui::widgets::plain_switch as switch;
use eframe::egui::{self, Color32, FontId, RichText, Sense, Stroke, Ui, Vec2};

pub(in crate::features::settings) fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Whether an item described by `text` should be drawn. When filtering, the first match on a
/// page also draws the "Page › Section" heading.
pub(in crate::features::settings) fn shown(ui: &mut Ui, t: &Theme, text: &str) -> bool {
    match matching_heading(text) {
        None => false,
        Some(h) => {
            if let Some(h) = h {
                ui.add_space(10.0);
                ui.label(RichText::new(h).size(t.small()).color(t.muted).strong());
                ui.add_space(2.0);
            }
            true
        }
    }
}

// ---- building blocks ------------------------------------------------------------------

pub(in crate::features::settings) fn section(ui: &mut Ui, title: &str, t: &Theme) {
    if filtering() {
        filter_section(title);
        return;
    }
    crate::ui::widgets::section(ui, t, title, t.muted);
}

/// One setting row: title and description on the left, a control on the right.
pub(in crate::features::settings) fn row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui),
) {
    if !shown(ui, t, &format!("{title} {desc}")) {
        return;
    }
    crate::ui::widgets::setting_row(ui, t, title, desc, control);
}

/// [`row`] with the control on its own line under the text.
pub(in crate::features::settings) fn row_below(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui),
) {
    if !shown(ui, t, &format!("{title} {desc}")) {
        return;
    }
    crate::ui::widgets::setting_row_below(ui, t, title, desc, control);
}

pub(in crate::features::settings) fn toggle(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    on: &mut bool,
) {
    row(ui, t, title, desc, |ui| switch(ui, on, t));
}

pub(in crate::features::settings) fn optional_toggle(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    on: &mut bool,
    available: bool,
    unavailable: &str,
) {
    let _ = optional_toggle_inner(ui, t, title, desc, on, available, unavailable);
}

fn optional_toggle_inner(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    on: &mut bool,
    available: bool,
    unavailable: &str,
) -> Option<egui::Rect> {
    let desc = if available {
        desc.to_owned()
    } else {
        format!("{desc}\n{unavailable}")
    };
    let mut control_rect = None;
    row(ui, t, title, &desc, |ui| {
        control_rect = Some(
            ui.add_enabled_ui(available, |ui| switch(ui, on, t))
                .response
                .rect,
        );
    });
    control_rect
}

pub(in crate::features::settings) fn choice<T: Clone + PartialEq>(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    row(ui, t, title, desc, |ui| {
        let current = options
            .iter()
            .find(|(v, _)| v == value)
            .map(|(_, l)| *l)
            .unwrap_or("");
        egui::ComboBox::from_id_salt(title)
            .selected_text(current)
            .width(170.0)
            .show_ui(ui, |ui| {
                for (v, l) in options {
                    ui.selectable_value(value, v.clone(), *l);
                }
            });
    });
}

/// A choice shown as colour circles; the name shows on hover and after the description.
pub(in crate::features::settings) fn color_choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut T,
    options: &[(T, Color32, &str)],
) {
    let current = options
        .iter()
        .find(|(v, ..)| v == value)
        .map_or("", |(_, _, l)| *l);
    row(ui, t, title, &format!("{desc} \u{b7} {current}"), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // Right to left, so the first option ends up leftmost.
        for (v, color, label) in options.iter().rev() {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
            let sel = v == value;
            let p = ui.painter();
            p.circle_filled(r.center(), 11.0, *color);
            p.circle_stroke(r.center(), 11.0, Stroke::new(1.0, t.line));
            if sel || resp.hovered() {
                let ring = if sel { t.text } else { t.muted };
                p.circle_stroke(r.center(), 14.0, Stroke::new(2.0, ring));
            }
            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *label)
            });
            if resp
                .on_hover_text(*label)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                *value = *v;
            }
        }
    });
}

/// Large selectable cards, used for theme and density.
pub(in crate::features::settings) fn cards<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &Theme,
    value: &mut T,
    options: &[(T, &str, &str)],
) {
    let words: Vec<String> = options.iter().map(|(_, l, d)| format!("{l} {d}")).collect();
    if !shown(ui, t, &words.join(" ")) {
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let w = ((ui.available_width() - 10.0 * (options.len() as f32 - 1.0))
            / options.len() as f32)
            .max(120.0);
        for (v, label, desc) in options {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 64.0), Sense::click());
            // One line; a longer description ends in "…" and shows whole on hover.
            let desc_text = *desc;
            let desc = crate::ui::widgets::trimmed(
                ui,
                desc_text,
                FontId::proportional(t.small()),
                t.muted,
                w - 28.0,
                1,
            );
            let resp = if desc.elided {
                resp.on_hover_text(desc_text)
            } else {
                resp
            };
            let sel = v == value;
            let fill = if sel {
                t.accent_soft
            } else if resp.hovered() {
                t.hover
            } else {
                t.card_fill()
            };
            let stroke = if sel {
                Stroke::new(1.5, t.accent)
            } else {
                Stroke::new(1.0, t.line)
            };
            ui.painter().rect(
                rect,
                t.card_radius(),
                fill,
                stroke,
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                rect.left_top() + Vec2::new(14.0, 14.0),
                egui::Align2::LEFT_TOP,
                *label,
                FontId::new(t.font, fonts::semibold()),
                t.text,
            );
            ui.painter()
                .galley(rect.left_top() + Vec2::new(14.0, 36.0), desc, t.muted);
            if resp.clicked() {
                *value = *v;
            }
        }
    });
}

pub(in crate::features::settings) const ACCENT_PRESETS: [[u8; 3]; 16] = [
    [0xef, 0x44, 0x44],
    [0xf9, 0x73, 0x16],
    [0xf5, 0x9e, 0x0b],
    [0x84, 0xcc, 0x16],
    [0x22, 0xc5, 0x5e],
    [0x10, 0xb9, 0x81],
    [0x14, 0xb8, 0xa6],
    [0x06, 0xb6, 0xd4],
    [0x0e, 0xa5, 0xe9],
    [0x3b, 0x82, 0xf6],
    [0x63, 0x66, 0xf1],
    [0x8b, 0x5c, 0xf6],
    [0xd9, 0x46, 0xef],
    [0xec, 0x48, 0x99],
    [0xf4, 0x3f, 0x5e],
    [0x64, 0x74, 0x8b],
];

/// A color button plus preset dots (right-to-left row).
/// The presets, then the colour button; drawn left to right under a [`row_below`] title.
pub(in crate::features::settings) fn color_picker(ui: &mut Ui, t: &Theme, color: &mut [u8; 3]) {
    ui.spacing_mut().item_spacing.x = crate::theme::space::XS;
    for c in ACCENT_PRESETS.iter() {
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
        let col = Color32::from_rgb(c[0], c[1], c[2]);
        ui.painter().circle_filled(r.center(), 7.0, col);
        if *color == *c {
            ui.painter()
                .circle_stroke(r.center(), 7.5, Stroke::new(2.0, t.text));
        }
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *color = *c;
        }
    }
    ui.add_space(crate::theme::space::S);
    ui.color_edit_button_srgb(color);
}

/// A setting row with a slider; returns whether the value changed.
/// A whole-number setting typed into a field. Only digits are kept; an empty field leaves the
/// value as it was.
pub(in crate::features::settings) fn number_row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut usize,
) {
    row(ui, t, title, desc, |ui| {
        // The typed text stays while the field has focus, so it can be emptied and retyped.
        let id = ui.make_persistent_id(("number-row", title));
        let mut text = ui
            .data(|d| d.get_temp::<String>(id))
            .unwrap_or_else(|| value.to_string());
        let response = crate::ui::widgets::field(ui, t, title, &mut text, "0", None, 110.0);
        if response.changed() {
            text.retain(|c| c.is_ascii_digit());
            if let Ok(n) = text.parse() {
                *value = n;
            }
        }
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text));
        } else {
            ui.data_mut(|d| d.remove::<String>(id));
        }
    });
}

pub(in crate::features::settings) fn slider_row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> bool {
    let mut changed = false;
    row(ui, t, title, desc, |ui| {
        changed =
            crate::ui::widgets::slider(ui, t, value, range, |v| format!("{v}{suffix}")).changed();
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

    fn render_toggle(
        context: &egui::Context,
        enabled: &mut bool,
        available: bool,
        events: Vec<Event>,
    ) -> Option<Rect> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 300.0))),
            events,
            ..Default::default()
        };
        let mut control_rect = None;
        let mut output = context.run_ui(input, |ui| {
            let theme = Theme::get(ui.ctx());
            control_rect = optional_toggle_inner(
                ui,
                &theme,
                "Linux",
                "Show WSL distributions in the sidebar only",
                enabled,
                available,
                "WSL is unavailable",
            );
        });
        output.textures_delta.clear();
        control_rect
    }

    fn click(context: &egui::Context, enabled: &mut bool, available: bool, pos: Pos2) {
        for pressed in [true, false] {
            let _ = render_toggle(
                context,
                enabled,
                available,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ],
            );
        }
    }

    #[test]
    fn unavailable_optional_toggle_cannot_change_saved_preference() {
        let context = egui::Context::default();
        let mut preference = true;
        let rect = render_toggle(&context, &mut preference, false, Vec::new()).unwrap();
        assert!(rect.width() > 0.0 && rect.height() > 0.0);
        let _ = render_toggle(&context, &mut preference, true, Vec::new());
        let _ = render_toggle(&context, &mut preference, false, Vec::new());
        assert!(preference);
        click(&context, &mut preference, false, rect.center());
        assert!(preference);

        let context = egui::Context::default();
        let mut preference = true;
        let rect = render_toggle(&context, &mut preference, true, Vec::new()).unwrap();
        click(&context, &mut preference, true, rect.center());
        assert!(!preference);
    }
}
