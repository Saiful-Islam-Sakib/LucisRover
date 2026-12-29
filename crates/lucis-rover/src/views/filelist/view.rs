//! Frame snapshots, column geometry and virtual viewport orchestration.

use super::{
    context::{Background, ListEnv, RowGeometry},
    geometry::*,
    layout::{Layout, Row},
    menus::Outcome,
};
use crate::{app::App, settings::ViewMode, theme::Theme};
use egui::{Pos2, Rect, ScrollArea, Ui, UiBuilder, Vec2};

impl App {
    pub(super) fn list_ui(
        &mut self,
        ui: &mut Ui,
        s: usize,
        view: ViewMode,
        scroll_to: Option<usize>,
        t: &Theme,
    ) -> Outcome {
        let mut out = Outcome::default();
        let full = ui.available_rect_before_wrap();
        let details = view == ViewMode::Details;
        let columns = view == ViewMode::Columns;
        // Small icons and column view share the one-line row layout.
        let one_line = columns || view == ViewMode::SmallIcons;
        let pad = if columns { 6.0 } else { PAD_X };
        let area = Rect::from_x_y_ranges(full.left() + pad..=full.right() - pad, full.y_range());
        let settings = &self.preferences.settings;
        let icons = &self.services.icons;
        let plugins = self.features.plugins.active.clone();
        let plugin_cache = &mut self.features.plugins.columns;
        let column_facts = &mut self.services.column_facts;
        let tags = &self.features.tags;
        let diff_pick = self.presentation.diff_pick.as_deref();
        let basket_n = self.features.basket.len();
        let folder_sizes = &self.services.folder_sizes;

        let dragging = self
            .navigation
            .drag
            .as_ref()
            .map(|d| d.paths.as_slice())
            .or(self.navigation.external_drag.as_deref());
        let side = &mut self.navigation.sides[s];
        let tab_id = side.tabs.active().id;
        let pane = &side.tabs.active().pane;
        let rename = &mut side.rename;
        let content_terms = side.tabs.active().search.content_terms.clone();
        let content_terms = if pane.is_results() {
            content_terms
        } else {
            Vec::new()
        };

        // Columns (Details only): name takes the remainder.
        let results = pane.is_results();
        let chosen = settings.details_columns();
        let shown = fit_columns(&chosen, results, area.width());
        let show_type = area.width() >= HIDE_TYPE_BELOW;
        let base = pane
            .current()
            .filter(|_| !crate::tags::is_tag_query(&side.tabs.active().search.text))
            .map(std::path::Path::to_path_buf);
        let base = base.as_deref();
        let git = if settings.git_status
            && crate::tools::ready(&self.services.components.state, crate::tools::Comp::Git)
        {
            base.and_then(|b| self.services.git.view(b))
        } else {
            None
        };
        let cmp = self.features.compare.as_ref().and_then(|c| c.view(s, base));
        let meta_w = |c: &[Shown]| c.iter().map(|c| c.width).sum::<f32>();
        // Plugin columns sit between Type and Size; they're dropped first when space is short.
        let mut plugin_cols = if details && show_type {
            crate::plugins_ui::columns_for(
                &plugins,
                &settings.plugin_columns_hidden,
                &mut (0..pane.len()).map(|i| pane.entry(i)),
            )
        } else {
            Vec::new()
        };
        while !plugin_cols.is_empty()
            && area.width()
                - 2.0 * ROW_PAD
                - meta_w(&shown)
                - plugin_cols.iter().map(|c| c.width).sum::<f32>()
                < MIN_NAME + 60.0
        {
            plugin_cols.pop();
        }
        let plugin_w: f32 = plugin_cols.iter().map(|c| c.width).sum();
        let name_w = (area.width() - 2.0 * ROW_PAD - meta_w(&shown) - plugin_w).max(0.0);

        let mut body = area;
        if details {
            let header = Rect::from_min_size(area.min, Vec2::new(area.width(), HEADER_H));
            body.min.y = header.bottom();
            let available = if details {
                crate::plugins_ui::all_columns(&plugins, &settings.plugin_columns_hidden)
            } else {
                Vec::new()
            };
            Self::header_ui(
                ui,
                header,
                name_w,
                (&shown, &chosen),
                (&plugin_cols, &available),
                pane,
                &mut out,
                t,
            );
        }

        let (mut tile_w, tile_h, icon) = tile_of(view, t);
        if columns {
            tile_w = body.width();
        }
        tile_w = tile_w.min(body.width().max(1.0));
        let per_row = if details {
            1
        } else {
            ((body.width() / tile_w).floor() as usize).max(1)
        };
        side.grid_cols = if details || columns { 0 } else { per_row };
        let header_h = if details { t.row } else { 36.0 };
        let layout = Layout::new(pane.len(), pane.groups(), per_row, tile_h, header_h);
        let total = layout.total();

        // Background: empty-space clicks clear the selection; right-click shows the folder menu.
        super::menus::background_ui(
            ui,
            body,
            Background {
                s,
                tab_id,
                pane,
                view,
                basket_n,
                plugins: &plugins,
            },
            &mut out,
        );

        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_x_y_ranges(
                    full.left()..=full.right(),
                    body.y_range(),
                ))
                .accessibility_role(egui::accesskit::Role::List)
                .accessibility_label("Files"),
        );
        let mut scroll = ScrollArea::vertical()
            .id_salt(("list", tab_id))
            .auto_shrink(false);
        if let Some(pos) = scroll_to
            && let Some((y0, y1)) = layout.span_of(pos)
        {
            let (offset, view_h) = side.scroll;
            let header_room = if pane.groups().is_empty() {
                0.0
            } else {
                header_h
            };
            if y0 - header_room < offset {
                scroll = scroll.vertical_scroll_offset((y0 - header_room).max(0.0));
            } else if y1 > offset + view_h {
                scroll = scroll.vertical_scroll_offset(y1 - view_h);
            }
        }

        let any_selected = pane.selection_summary().0 > 0;
        let cursor = pane.cursor_pos();
        let mut env = ListEnv {
            s,
            tab_id,
            pane,
            rename,
            t,
            settings,
            icons,
            plugin_cols: &plugin_cols,
            plugins: &plugins,
            plugin_cache,
            column_facts,
            tags,
            diff_pick,
            folder_sizes,
            dragging,
            git,
            cmp,
            content_terms: &content_terms,
            snippets: &mut self.services.snippets,
            tips: &self.services.tips,
            any_selected,
            cursor,
            base,
            geometry: RowGeometry {
                details,
                columns,
                one_line,
                name_w,
                facts: wanted_facts(&shown),
                shown,
                icon,
            },
        };
        let output = scroll.show_viewport(&mut child, |ui, viewport| {
            ui.set_min_size(Vec2::new(full.width(), total));
            let origin = Pos2::new(area.left(), ui.max_rect().top());
            for (y, h, row) in layout.visible(viewport.top(), viewport.bottom(), header_h) {
                match row {
                    Row::Header(g) => {
                        let rect = Rect::from_min_size(
                            origin + Vec2::new(0.0, y),
                            Vec2::new(area.width(), h),
                        );

                        super::rows::group_header(ui, g, rect, &env, &mut out);
                    }
                    Row::Items(start, n) => {
                        for k in 0..n {
                            let pos = start + k;
                            let rect = if details {
                                Rect::from_min_size(
                                    origin + Vec2::new(0.0, y),
                                    Vec2::new(area.width(), h),
                                )
                            } else {
                                Rect::from_min_size(
                                    origin + Vec2::new(k as f32 * tile_w, y),
                                    Vec2::new(tile_w, h),
                                )
                                .shrink(2.0)
                            };

                            let mut item_ui = ui.new_child(UiBuilder::new().max_rect(rect));
                            item_ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                            super::rows::row_ui(&mut item_ui, pos, rect, h, &mut env, &mut out);
                        }
                    }
                }
            }
        });
        if dragging.is_some()
            && let Some(dir) = side
                .tabs
                .active()
                .pane
                .current()
                .filter(|p| !lucis_rover_core::path::is_page(p))
        {
            crate::dragdrop::target(ui, body, dir, &mut out.drop);
        }
        if details && let Some(error) = env.column_facts.pump(&crate::ui::repaint::wake(ui.ctx())) {
            out.notice = Some(error);
        }
        side.scroll = (output.state.clamped_offset().y, output.inner_rect.height());
        side.cursor_rect = out.cursor_rect;
        out
    }
}

/// Slow details the shown columns need from [`crate::services::column_facts`].
fn wanted_facts(shown: &[Shown]) -> crate::services::column_facts::Wanted {
    use crate::settings::DetailColumn as D;
    let has = |c: D| shown.iter().any(|s| s.shows == c);
    crate::services::column_facts::Wanted {
        times: has(D::Created) || has(D::Accessed),
        owner: has(D::Owner),
        media: has(D::Dimensions) || has(D::Length),
    }
}
