//! Sortable, resizable and accessible Details column headers.

use super::{
    geometry::{HEADER_H, ROW_PAD, Shown},
    menus::{BgAction, Outcome, group_menu, sort_menu},
};
use crate::settings::{ColumnWidth, DetailColumn};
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
        (shown, chosen): (&[Shown], &[ColumnWidth]),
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
        // (label, sort key, x, width, right-aligned, chosen column)
        #[allow(clippy::type_complexity)]
        let mut columns: Vec<(
            &str,
            Option<SortKey>,
            f32,
            f32,
            bool,
            Option<DetailColumn>,
        )> = vec![("Name", Some(SortKey::Name), x, name_w, false, None)];
        x += name_w;
        let last = shown.len().saturating_sub(1);
        for (i, c) in shown.iter().enumerate() {
            if i == last {
                for p in plugin_cols {
                    columns.push((p.title.as_str(), None, x, p.width, p.right, None));
                    x += p.width;
                }
            }
            let key = match c.shows {
                DetailColumn::Modified => Some(SortKey::Modified),
                DetailColumn::Type => Some(SortKey::Type),
                DetailColumn::Folder => Some(SortKey::Folder),
                DetailColumn::Size => Some(SortKey::Size),
                _ => None,
            };
            let right = matches!(c.shows, DetailColumn::Size | DetailColumn::Length);
            columns.push((c.shows.label(), key, x, c.width, right, Some(c.column)));
            x += c.width;
        }
        let mut new_columns: Option<Vec<ColumnWidth>> = None;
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
                ui.separator();
                column_menu(ui, chosen, ci, &mut new_columns);
            });
            // Resize handle on the left edge of each chosen column.
            if let Some(ci) = ci {
                let handle = Rect::from_center_size(
                    Pos2::new(cx, header.center().y),
                    Vec2::new(8.0, HEADER_H),
                );
                let h = ui.interact(
                    handle,
                    ui.scope_id().with(("hdr-resize", ci)),
                    Sense::click_and_drag(),
                );
                if h.hovered() || h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    ui.painter()
                        .vline(cx, header.y_range().shrink(8.0), Stroke::new(1.0, t.faint));
                }
                if h.dragged() && h.drag_delta().x != 0.0 {
                    let width = (w - h.drag_delta().x).clamp(50.0, 600.0);
                    new_columns = Some(with_width(chosen, ci, width));
                }
                if h.double_clicked() {
                    new_columns = Some(with_width(chosen, ci, ci.default_width()));
                }
            }
        }
        if new_columns.is_some() {
            out.columns = new_columns;
        }
        if let Some(sv) = sort_out {
            out.sort = Some(sv);
        }
        if let Some(g) = group_out {
            out.background = Some(BgAction::Group(g));
        }
    }
}

fn with_width(chosen: &[ColumnWidth], column: DetailColumn, width: f32) -> Vec<ColumnWidth> {
    chosen
        .iter()
        .map(|c| ColumnWidth {
            column: c.column,
            width: if c.column == column { width } else { c.width },
        })
        .collect()
}

/// Header menu entries that add, remove and move Details columns; `here` is the column
/// right-clicked (None for Name).
fn column_menu(
    ui: &mut Ui,
    chosen: &[ColumnWidth],
    here: Option<DetailColumn>,
    out: &mut Option<Vec<ColumnWidth>>,
) {
    ui.menu_button(theme::mi("Choose columns"), |ui| {
        for column in DetailColumn::ALL {
            let mut on = chosen.iter().any(|c| c.column == column);
            let label = if column == DetailColumn::Folder {
                "Folder (search results)"
            } else {
                column.label()
            };
            if ui.checkbox(&mut on, label).clicked() {
                *out = Some(toggled(chosen, column));
            }
        }
        ui.separator();
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::UNDO,
                "Reset columns",
            ))
            .clicked()
        {
            *out = Some(
                [
                    DetailColumn::Modified,
                    DetailColumn::Type,
                    DetailColumn::Size,
                ]
                .map(|column| ColumnWidth {
                    column,
                    width: column.default_width(),
                })
                .to_vec(),
            );
            ui.close();
        }
    });
    if let Some(column) = here
        && let Some(i) = chosen.iter().position(|c| c.column == column)
    {
        if ui
            .add_enabled(
                i > 0,
                crate::ui::widgets::icon_text(crate::theme::glyph::CHEVRON_LEFT, "Move left"),
            )
            .clicked()
        {
            let mut v = chosen.to_vec();
            v.swap(i, i - 1);
            *out = Some(v);
        }
        if ui
            .add_enabled(
                i + 1 < chosen.len(),
                crate::ui::widgets::icon_text(crate::theme::glyph::CHEVRON_RIGHT, "Move right"),
            )
            .clicked()
        {
            let mut v = chosen.to_vec();
            v.swap(i, i + 1);
            *out = Some(v);
        }
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::REMOVE,
                &format!("Hide {}", column.label()),
            ))
            .clicked()
        {
            *out = Some(toggled(chosen, column));
        }
    }
}

/// Adds `column` (before a trailing Size) or removes it.
fn toggled(chosen: &[ColumnWidth], column: DetailColumn) -> Vec<ColumnWidth> {
    let mut v = chosen.to_vec();
    if let Some(i) = v.iter().position(|c| c.column == column) {
        v.remove(i);
    } else {
        let at = if v.last().is_some_and(|c| c.column == DetailColumn::Size) {
            v.len() - 1
        } else {
            v.len()
        };
        v.insert(
            at,
            ColumnWidth {
                column,
                width: column.default_width(),
            },
        );
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_columns_go_before_size_and_toggling_again_removes_them() {
        let start = [DetailColumn::Modified, DetailColumn::Size]
            .map(|column| ColumnWidth {
                column,
                width: 100.0,
            })
            .to_vec();
        let added = toggled(&start, DetailColumn::Owner);
        let kinds: Vec<_> = added.iter().map(|c| c.column).collect();
        assert_eq!(
            kinds,
            [
                DetailColumn::Modified,
                DetailColumn::Owner,
                DetailColumn::Size
            ]
        );
        assert_eq!(added[1].width, DetailColumn::Owner.default_width());
        assert_eq!(toggled(&added, DetailColumn::Owner), start);
        assert_eq!(with_width(&start, DetailColumn::Size, 70.0)[1].width, 70.0);
    }
}
