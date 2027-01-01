use eframe::egui::{
    self, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};

use crate::theme::{self, Theme};

use super::field_fill;

pub(crate) fn field(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    icon: Option<char>,
    width: f32,
) -> Response {
    field_impl(ui, t, key, text, hint, icon, width, false, false)
}

/// [`field`] with a danger border while `invalid`; put a [`super::field_error`] under it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_flagged(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    icon: Option<char>,
    width: f32,
    invalid: bool,
) -> Response {
    field_impl(ui, t, key, text, hint, icon, width, false, invalid)
}

pub(crate) fn secret_field(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    field_impl(ui, t, key, text, hint, None, width, true, false)
}

#[allow(clippy::too_many_arguments)]
fn field_impl(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    icon: Option<char>,
    width: f32,
    password: bool,
    invalid: bool,
) -> Response {
    let id = ui.make_persistent_id(("search-field", key));
    let focused = ui.memory(|m| m.has_focus(id));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let fill = field_fill(t);
    let fr = t.round(7.0, rect.height());
    ui.painter().rect(
        rect,
        fr,
        fill,
        Stroke::new(
            if focused || invalid { 1.5 } else { 1.0 },
            if invalid {
                t.danger
            } else if focused {
                t.accent
            } else {
                t.line
            },
        ),
        StrokeKind::Inside,
    );
    theme::sheen(ui.painter(), rect, fr, t, 0.35, false);
    let mut left = rect.left() + 12.0;
    if let Some(g) = icon {
        theme::paint_glyph(
            ui,
            Pos2::new(left + 7.0, rect.center().y),
            g,
            13.0,
            if focused { t.accent } else { t.muted },
        );
        left += 22.0;
    }
    let inner = Rect::from_x_y_ranges(left..=rect.right() - 8.0, rect.y_range());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child
        .centered_and_justified(|ui| {
            ui.add(
                TextEdit::singleline(text)
                    .id(id)
                    .password(password)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new(hint).color(t.faint))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(inner.width()),
            )
        })
        .inner
}
