//! One-line rows and medium/large icon tiles.

use super::{
    context::{ItemPaint, ListEnv, NameLayout},
    entry::paint_icon,
};
use crate::theme::{self, glyph};
use egui::{FontId, Pos2, Rect, Ui, Vec2};

pub(super) fn line(ui: &Ui, env: &ListEnv<'_>, item: &ItemPaint<'_>) -> NameLayout {
    let t = env.t;
    let icons = env.icons;
    let checkboxes = env.settings.checkboxes;
    let columns = env.geometry.columns;
    let icon = env.geometry.icon;
    let ItemPaint {
        e,
        rect,
        name,
        color,
        renaming,
        selected,
        gs,
        cs,
        tagged,
        ..
    } = *item;
    let mut elided = false;

    let mut x = rect.left() + 8.0;
    if checkboxes {
        x += 22.0;
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(x + icon / 2.0, rect.center().y),
        Vec2::splat(icon),
    );
    paint_icon(ui, icon_rect, e, t, icons);
    let right = if columns && e.is_dir {
        theme::paint_glyph(
            ui,
            Pos2::new(rect.right() - 11.0, rect.center().y),
            glyph::CHEVRON_RIGHT,
            8.0,
            if selected { t.text } else { t.faint },
        );
        rect.right() - 22.0
    } else {
        rect.right() - 8.0
    };
    let right = right - crate::ui::widgets::git_badge(ui, right, rect.center().y, gs, e.is_dir, t);
    let right = right - crate::compare_ui::badge(ui, right, rect.center().y, cs, e.is_dir, t);
    let right =
        (right - crate::tags_ui::dots(ui, right, rect.center().y, tagged, t)).max(x + icon + 29.0);
    let name_rect = Rect::from_x_y_ranges(x + icon + 9.0..=right, rect.y_range());
    if !renaming {
        elided = theme::paint_text(
            ui,
            name_rect,
            name,
            FontId::proportional(t.font - 0.5),
            color,
            false,
        );
    }

    NameLayout { name_rect, elided }
}

pub(super) fn tile(ui: &Ui, env: &ListEnv<'_>, item: &ItemPaint<'_>) -> NameLayout {
    let t = env.t;
    let icons = env.icons;
    let icon = env.geometry.icon;
    let ItemPaint {
        e,
        rect,
        name,
        color,
        renaming,
        gs,
        cs,
        tagged,
        ..
    } = *item;
    let mut elided = false;

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 8.0 + icon / 2.0),
        Vec2::splat(icon),
    );
    paint_icon(ui, icon_rect, e, t, icons);
    crate::ui::widgets::git_badge(ui, rect.left() + 22.0, rect.top() + 12.0, gs, e.is_dir, t);
    crate::tags_ui::dots(ui, rect.right() - 6.0, rect.top() + 10.0, tagged, t);
    crate::compare_ui::badge(
        ui,
        rect.right() - 6.0,
        rect.bottom() - 12.0,
        cs,
        e.is_dir,
        t,
    );
    let name_rect = Rect::from_x_y_ranges(
        rect.left() + 6.0..=rect.right() - 6.0,
        icon_rect.bottom() + 6.0..=rect.bottom() - 4.0,
    );
    if !renaming {
        elided = paint_wrapped_name(ui, name_rect, name, t.font - 1.0, color);
    }

    NameLayout { name_rect, elided }
}

/// Up to two centered lines for icon views; returns whether the name was shortened.
fn paint_wrapped_name(ui: &Ui, rect: Rect, name: &str, size: f32, color: egui::Color32) -> bool {
    use egui::text::{LayoutJob, TextWrapping};
    let mut job = LayoutJob::simple(
        name.to_owned(),
        FontId::proportional(size),
        color,
        rect.width(),
    );
    job.wrap = TextWrapping {
        max_width: rect.width(),
        max_rows: 2,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    job.halign = egui::Align::Center;
    let g = ui.painter().layout_job(job);
    let elided = g.elided;
    ui.painter()
        .galley(Pos2::new(rect.center().x, rect.top()), g, color);
    elided
}
