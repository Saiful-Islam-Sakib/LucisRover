//! Details-row names, metadata, status marks and plugin columns.

use super::{
    context::{ItemPaint, ListEnv, NameLayout},
    entry::{paint_icon, result_folder},
    geometry::ROW_PAD,
};
use crate::settings::DetailColumn as D;
use crate::theme;
use egui::{FontId, Pos2, Rect, Ui, Vec2};
use lucis_rover_core::format::{format_size, format_time};

pub(super) fn paint(ui: &Ui, env: &mut ListEnv<'_>, item: &ItemPaint<'_>) -> NameLayout {
    let base = env.base;
    let t = env.t;
    let icons = env.icons;
    let folder_sizes = env.folder_sizes;
    let plugin_cache = &mut *env.plugin_cache;
    let checkboxes = env.settings.checkboxes;
    let name_w = env.geometry.name_w;
    let wanted = env.geometry.facts;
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
    let facts = if wanted.any() {
        env.column_facts
            .get(&e.path, e.modified, e.is_dir, wanted)
            .cloned()
    } else {
        None
    };
    let last = env.geometry.shown.len().saturating_sub(1);
    for (i, c) in env.geometry.shown.iter().enumerate() {
        // Plugin columns sit before the last built-in column.
        if i == last {
            mx = plugin_columns(ui, env.plugin_cols, plugin_cache, e, rect, mx, &meta, t);
        }
        let text = match c.shows {
            D::Modified => e.modified.map(format_time).unwrap_or_default(),
            D::Type => e.type_label(),
            D::Folder => result_folder(base, &e.path),
            D::Size => match e.size {
                Some(s) => format_size(s),
                None if e.is_dir && folder_sizes.pending(&e.path) => "…".to_owned(),
                None => String::new(),
            },
            D::Created => facts
                .as_ref()
                .and_then(|f| f.created)
                .map(format_time)
                .unwrap_or_default(),
            D::Accessed => facts
                .as_ref()
                .and_then(|f| f.accessed)
                .map(format_time)
                .unwrap_or_default(),
            D::Attributes => attributes(e),
            D::Extension if e.is_dir => String::new(),
            D::Extension => e.extension.clone(),
            D::Owner => facts
                .as_ref()
                .and_then(|f| f.owner.clone())
                .unwrap_or_default(),
            D::Dimensions => facts
                .as_ref()
                .and_then(|f| f.dimensions.clone())
                .unwrap_or_default(),
            D::Length => facts
                .as_ref()
                .and_then(|f| f.length.clone())
                .unwrap_or_default(),
        };
        let right = matches!(c.shows, D::Size | D::Length);
        let r = if right {
            Rect::from_x_y_ranges(mx..=mx + c.width - 7.0, rect.y_range())
        } else {
            Rect::from_x_y_ranges(mx..=mx + c.width - 10.0, rect.y_range())
        };
        theme::paint_text(ui, r, &text, meta.clone(), t.muted, right);
        mx += c.width;
    }
    if env.geometry.shown.is_empty() {
        plugin_columns(ui, env.plugin_cols, plugin_cache, e, rect, mx, &meta, t);
    }

    NameLayout { name_rect, elided }
}

/// Explorer-style attribute letters: Read-only, Hidden, System, Compressed, Encrypted, Link.
fn attributes(e: &lucis_rover_core::entry::Entry) -> String {
    [
        (e.readonly, 'R'),
        (e.hidden, 'H'),
        (e.system, 'S'),
        (e.compressed, 'C'),
        (e.encrypted, 'E'),
        (e.is_link, 'L'),
    ]
    .into_iter()
    .filter_map(|(on, letter)| on.then_some(letter))
    .collect()
}

#[allow(clippy::too_many_arguments)]
fn plugin_columns(
    ui: &Ui,
    plugin_cols: &[crate::plugins_ui::ColRef],
    plugin_cache: &mut crate::services::plugins::ColumnCache,
    e: &lucis_rover_core::entry::Entry,
    rect: Rect,
    mut mx: f32,
    meta: &FontId,
    t: &crate::theme::Theme,
) -> f32 {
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
    mx
}
