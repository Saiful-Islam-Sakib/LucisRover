//! Sortable, resizable and accessible Details column headers.

use super::{
    geometry::{HEADER_H, ROW_PAD},
    menus::{BgAction, Outcome, group_menu, sort_menu},
};
use crate::{
    app::App,
    theme::{self, Theme, glyph},
};
use egui::{FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use lucis_rover_core::{pane::Pane, sort::SortKey};

impl App {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn header_ui(
        ui: &mut Ui,
        header: Rect,
        name_w: f32,
        cols: &mut [f32; 3],
        (show_date, show_type): (bool, bool),
        (plugin_cols, available): (&[crate::plugins_ui::ColRef], &[(String, String, bool)]),
        pane: &Pane,
        out: &mut Outcome,
        t: &Theme,
    ) {
        let painter = ui.painter();
        painter.hline(
            header.x_range(),
            header.bottom() - 0.5,
            Stroke::new(1.0, t.line),
        );
        let sort = pane.sort();
        let font = FontId::proportional(t.small());
        let mut x = header.left() + ROW_PAD;
        // (label, sort key, x, width, right-aligned, resizable column index)
        #[allow(clippy::type_complexity)]
        let mut columns: Vec<(&str, Option<SortKey>, f32, f32, bool, Option<usize>)> =
            vec![("Name", Some(SortKey::Name), x, name_w, false, None)];
        x += name_w;
        if show_date {
            columns.push((
                "Date modified",
                Some(SortKey::Modified),
                x,
                cols[0],
                false,
                Some(0),
            ));
            x += cols[0];
        }
        if show_type && pane.is_results() {
            columns.push(("Folder", Some(SortKey::Folder), x, cols[1], false, Some(1)));
            x += cols[1];
        } else if show_type {
            columns.push(("Type", Some(SortKey::Type), x, cols[1], false, Some(1)));
            x += cols[1];
        }
        for c in plugin_cols {
            columns.push((c.title.as_str(), None, x, c.width, c.right, None));
            x += c.width;
        }
        let size_w = header.right() - ROW_PAD - x;
        columns.push(("Size", Some(SortKey::Size), x, size_w, true, Some(2)));
        let mut group_out = None;
        let mut sort_out = None;
        for (label, key, cx, w, right, ci) in columns {
            let r = Rect::from_x_y_ranges(cx..=cx + w, header.y_range());
            let resp = ui.interact(r, ui.scope_id().with(("hdr", label)), Sense::click());
            crate::accessibility::set_node(
                ui,
                resp.id,
                egui::accesskit::Role::ColumnHeader,
                label,
                None,
                None,
            );
            if resp.hovered() {
                ui.painter()
                    .rect_filled(r.shrink2(Vec2::new(0.0, 4.0)), 4, t.hover);
            }
            let active = key == Some(sort.key);
            let g = theme::galley(
                ui,
                label,
                font.clone(),
                if active { t.text } else { t.muted },
                w - 24.0,
            );
            let gw = g.size().x;
            let tx = if right {
                r.right() - 7.0 - gw
            } else {
                r.left()
            };
            ui.painter()
                .galley(Pos2::new(tx, r.center().y - g.size().y / 2.0), g, t.muted);
            if active {
                let ax = if right { tx - 10.0 } else { tx + gw + 9.0 };
                theme::paint_glyph(
                    ui,
                    Pos2::new(ax, r.center().y + 1.0),
                    if sort.ascending {
                        glyph::CHEVRON_UP
                    } else {
                        glyph::CHEVRON_DOWN
                    },
                    8.0,
                    t.faint,
                );
            }
            if resp.clicked()
                && let Some(key) = key
            {
                out.sort = Some(sort.toggled(key));
            }
            resp.context_menu(|ui| {
                ui.menu_button(theme::mi("Sort by"), |ui| {
                    sort_menu(ui, sort, &mut sort_out)
                });
                ui.menu_button(theme::mi("Group by"), |ui| {
                    group_menu(ui, pane.group_by(), &mut group_out)
                });
                if !available.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new("Plugin columns")
                            .size(t.small())
                            .color(t.muted),
                    );
                    for (k, title, shown) in available {
                        let mut on = *shown;
                        if ui.checkbox(&mut on, title.as_str()).clicked() {
                            out.plugin_column = Some(k.clone());
                        }
                    }
                }
            });
            // Resize handle on the left edge of each metadata column.
            if let Some(ci) = ci {
                let handle = Rect::from_center_size(
                    Pos2::new(cx, header.center().y),
                    Vec2::new(8.0, HEADER_H),
                );
                let h = ui.interact(
                    handle,
                    ui.scope_id().with(("hdr-resize", ci)),
                    Sense::drag(),
                );
                if h.hovered() || h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    ui.painter()
                        .vline(cx, header.y_range().shrink(8.0), Stroke::new(1.0, t.faint));
                }
                if h.dragged() {
                    cols[ci] = (cols[ci] - h.drag_delta().x).clamp(50.0, 600.0);
                }
                if h.double_clicked() {
                    cols[ci] = crate::settings::DEFAULT_COLUMNS[ci];
                }
            }
        }
        if let Some(sv) = sort_out {
            out.sort = Some(sv);
        }
        if let Some(g) = group_out {
            out.background = Some(BgAction::Group(g));
        }
    }
}
