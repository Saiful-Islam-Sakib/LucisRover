//! Details-row names, metadata, status marks and plugin columns.

use super::{
    context::{ItemPaint, ListEnv, NameLayout},
    entry::{paint_icon, result_folder},
    geometry::ROW_PAD,
};
use crate::theme;
use egui::{FontId, Pos2, Rect, Ui, Vec2};
use lucis_rover_core::format::{format_size, format_time};

pub(super) fn paint(ui: &Ui, env: &mut ListEnv<'_>, item: &ItemPaint<'_>) -> NameLayout {
    let results = env.results;
    let base = env.base;
    let t = env.t;
    let icons = env.icons;
    let folder_sizes = env.folder_sizes;
    let plugin_cols = env.plugin_cols;
    let plugin_cache = &mut *env.plugin_cache;
    let checkboxes = env.settings.checkboxes;
    let name_w = env.geometry.name_w;
    let cols = &env.geometry.cols;
    let show_date = env.geometry.show_date;
    let show_type = env.geometry.show_type;
    let ItemPaint {
        e,
        rect,
        h,
        name,
        color,
        renaming,
        gs,
        cs,
        tagged,
        ..
    } = *item;
    let mut elided = false;

    let mut x = rect.left() + ROW_PAD;
    if checkboxes {
        x += 26.0;
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(x + 12.0, rect.center().y),
        Vec2::new(24.0, (h - 10.0).min(26.0)),
    );
    paint_icon(ui, icon_rect, e, t, icons);
    x += 24.0 + 11.0;
    let mut name_right = rect.left() + ROW_PAD + name_w - 8.0;
    name_right -= crate::ui::widgets::git_badge(ui, name_right, rect.center().y, gs, e.is_dir, t);
    name_right -= crate::compare_ui::badge(ui, name_right, rect.center().y, cs, e.is_dir, t);
    name_right -= crate::tags_ui::dots(ui, name_right, rect.center().y, tagged, t);
    name_right = name_right.max(x + 20.0);
    let name_rect = Rect::from_x_y_ranges(x..=name_right, rect.y_range());
    if !renaming {
        elided = theme::paint_text(
            ui,
            name_rect,
            name,
            FontId::proportional(t.font),
            color,
            false,
        );
    }
    let mut mx = rect.left() + ROW_PAD + name_w;
    let meta = FontId::proportional(t.font - 2.0);
    if show_date {
        let r = Rect::from_x_y_ranges(mx..=mx + cols[0] - 10.0, rect.y_range());
        theme::paint_text(
            ui,
            r,
            &e.modified.map(format_time).unwrap_or_default(),
            meta.clone(),
            t.muted,
            false,
        );
        mx += cols[0];
    }
    if show_type {
        let r = Rect::from_x_y_ranges(mx..=mx + cols[1] - 10.0, rect.y_range());
        theme::paint_text(
            ui,
            r,
            &if results {
                result_folder(base, &e.path)
            } else {
                e.type_label()
            },
            meta.clone(),
            t.muted,
            false,
        );
        mx += cols[1];
    }
    for c in plugin_cols {
        if c.wants(e)
            && let Some(value) = plugin_cache.value(c, e)
        {
            let r = Rect::from_x_y_ranges(mx..=mx + c.width - 10.0, rect.y_range());
            match value {
                Ok(value) => {
                    theme::paint_text(ui, r, &value, meta.clone(), t.muted, c.right);
                }
                Err(error) => {
                    theme::paint_text(ui, r, "!", meta.clone(), t.warn, c.right);
                    ui.interact(
                        r,
                        ui.scope_id().with(("plugin-column-error", &c.key, &e.path)),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(error.as_ref());
                }
            }
        }
        mx += c.width;
    }
    let r = Rect::from_x_y_ranges(mx..=rect.right() - ROW_PAD - 7.0, rect.y_range());
    theme::paint_text(
        ui,
        r,
        &match e.size {
            Some(s) => format_size(s),
            None if e.is_dir && folder_sizes.pending(&e.path) => "…".to_owned(),
            None => String::new(),
        },
        meta,
        t.muted,
        true,
    );

    NameLayout { name_rect, elided }
}
