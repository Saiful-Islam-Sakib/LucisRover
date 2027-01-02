//! A date field that opens a month calendar; nothing can be typed, so the value is always a
//! valid date ("YYYY-MM-DD") or empty.

use chrono::{Datelike, Local, Months, NaiveDate};
use eframe::egui::{
    self, FontId, Id, Popup, PopupCloseBehavior, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};

use crate::theme::{self, Theme, glyph};

use super::{field_fill, ghost_button, icon_button_sized};

const FORMAT: &str = "%Y-%m-%d";
const CELL: Vec2 = Vec2::new(34.0, 30.0);
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// A field-sized button showing `value` (or `hint`) that opens a calendar. Marks the response
/// changed when a day is picked or the date is cleared.
pub(crate) fn date_field(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    value: &mut String,
    hint: &str,
    width: f32,
    invalid: bool,
) -> Response {
    let date = NaiveDate::parse_from_str(value.trim(), FORMAT).ok();
    let popup_id = ui.make_persistent_id(("date-field", key));
    let month_id = popup_id.with("month");
    let open = Popup::is_id_open(ui.ctx(), popup_id);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let label = date.map_or_else(
        || hint.to_owned(),
        |d| format!("{hint} {}", d.format(FORMAT)),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));

    let fr = t.round(7.0, rect.height());
    let (width_px, stroke) = if invalid {
        (1.5, t.danger)
    } else if open || resp.has_focus() {
        (1.5, t.accent)
    } else if resp.hovered() {
        (1.0, t.muted)
    } else {
        (1.0, t.line)
    };
    ui.painter().rect(
        rect,
        fr,
        field_fill(t),
        Stroke::new(width_px, stroke),
        StrokeKind::Inside,
    );
    theme::sheen(ui.painter(), rect, fr, t, 0.35, false);
    theme::paint_glyph(
        ui,
        Pos2::new(rect.left() + 19.0, rect.center().y),
        glyph::CALENDAR,
        13.0,
        if open { t.accent } else { t.muted },
    );
    let (text, color) = match date {
        Some(d) => (d.format(FORMAT).to_string(), t.text),
        None => (hint.to_owned(), t.faint),
    };
    let g = theme::galley(
        ui,
        &text,
        FontId::proportional(t.font),
        color,
        rect.width() - 70.0,
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);

    if date.is_some() {
        let clear = Rect::from_center_size(
            Pos2::new(rect.right() - 18.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(clear));
        if icon_button_sized(&mut child, glyph::CLOSE, true, 24.0, 10.0)
            .on_hover_text("Clear date")
            .clicked()
        {
            value.clear();
            resp.mark_changed();
        }
    }

    if resp.clicked() && !open {
        let shown = first_of_month(date.unwrap_or_else(|| Local::now().date_naive()));
        ui.data_mut(|d| d.insert_temp(month_id, shown));
    }
    let picked = Popup::from_toggle_button_response(&resp)
        .id(popup_id)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        // Opaque, like the bookmark editor: the day grid is unreadable over the form.
        .frame(
            egui::Frame::popup(ui.style())
                .fill(ui.visuals().window_fill.to_opaque().gamma_multiply(0.97))
                .inner_margin(egui::Margin::same(10)),
        )
        .show(|ui| calendar(ui, t, month_id, date))
        .and_then(|r| r.inner);
    if let Some(day) = picked {
        *value = day.format(FORMAT).to_string();
        Popup::close_id(ui.ctx(), popup_id);
        resp.mark_changed();
    }
    resp
}

/// One month of days; returns the day clicked.
fn calendar(
    ui: &mut Ui,
    t: &Theme,
    month_id: Id,
    selected: Option<NaiveDate>,
) -> Option<NaiveDate> {
    let today = Local::now().date_naive();
    let mut month = ui
        .data(|d| d.get_temp::<NaiveDate>(month_id))
        .unwrap_or_else(|| first_of_month(selected.unwrap_or(today)));
    let mut picked = None;
    let grid_w = CELL.x * 7.0;
    ui.set_width(grid_w);
    ui.spacing_mut().item_spacing = Vec2::ZERO;

    ui.horizontal(|ui| {
        if icon_button_sized(ui, glyph::CHEVRON_LEFT, true, 30.0, 11.0)
            .on_hover_text("Previous month")
            .clicked()
        {
            month = month.checked_sub_months(Months::new(1)).unwrap_or(month);
        }
        let (r, _) = ui.allocate_exact_size(Vec2::new(grid_w - 60.0, 30.0), Sense::hover());
        let title = month.format("%B %Y").to_string();
        let g = theme::galley(
            ui,
            &title,
            FontId::proportional(t.label()),
            t.text,
            r.width(),
        );
        ui.painter().galley(r.center() - g.size() / 2.0, g, t.text);
        if icon_button_sized(ui, glyph::CHEVRON_RIGHT, true, 30.0, 11.0)
            .on_hover_text("Next month")
            .clicked()
        {
            month = month.checked_add_months(Months::new(1)).unwrap_or(month);
        }
    });
    ui.add_space(4.0);

    let font = FontId::proportional(t.small() + 1.0);
    ui.horizontal(|ui| {
        for name in WEEKDAYS {
            let (r, _) = ui.allocate_exact_size(Vec2::new(CELL.x, 22.0), Sense::hover());
            let g = theme::galley(ui, name, font.clone(), t.faint, CELL.x);
            ui.painter().galley(r.center() - g.size() / 2.0, g, t.faint);
        }
    });

    let mut day = grid_start(month);
    for _ in 0..6 {
        ui.horizontal(|ui| {
            for _ in 0..7 {
                let (r, resp) = ui.allocate_exact_size(CELL, Sense::click());
                let inside = r.shrink(2.0);
                let radius = t.round(6.0, inside.height());
                let is_selected = selected == Some(day);
                if is_selected {
                    theme::gloss_fill(ui.painter(), inside, radius, t.accent_soft, t);
                    ui.painter().rect_stroke(
                        inside,
                        radius,
                        Stroke::new(1.0, t.accent),
                        StrokeKind::Inside,
                    );
                } else if resp.hovered() {
                    ui.painter().rect_filled(inside, radius, t.hover);
                }
                if day == today && !is_selected {
                    ui.painter().rect_stroke(
                        inside,
                        radius,
                        Stroke::new(1.0, t.muted),
                        StrokeKind::Inside,
                    );
                }
                let color = if is_selected {
                    t.accent
                } else if day.month() == month.month() {
                    t.text
                } else {
                    t.faint
                };
                let g = theme::galley(ui, &day.day().to_string(), font.clone(), color, CELL.x);
                ui.painter().galley(r.center() - g.size() / 2.0, g, color);
                let label = day.format("%A %-d %B %Y").to_string();
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    picked = Some(day);
                }
                day = day.succ_opt().unwrap_or(day);
            }
        });
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ghost_button(ui, t, None, "Today", false).clicked() {
            picked = Some(today);
        }
    });
    ui.data_mut(|d| d.insert_temp(month_id, month));
    picked
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

/// The Monday on or before the first of `month`: the grid's top-left day.
fn grid_start(month: NaiveDate) -> NaiveDate {
    let first = first_of_month(month);
    first - chrono::Days::new(u64::from(first.weekday().num_days_from_monday()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_starts_on_the_monday_before_the_first() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        // 1 January 2027 is a Friday.
        assert_eq!(grid_start(d(2027, 1, 15)), d(2026, 12, 28));
        // 1 February 2027 is a Monday.
        assert_eq!(grid_start(d(2027, 2, 20)), d(2027, 2, 1));
    }
}
