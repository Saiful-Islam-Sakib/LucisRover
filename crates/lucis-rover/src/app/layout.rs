//! Split-pane, classic and liquid window layout composition.

use super::App;
use crate::theme::Theme;
use eframe::egui::{
    self, CentralPanel, CursorIcon, Frame, Panel, Rect, Sense, Stroke, Ui, UiBuilder,
};

/// Default height of the terminal panel.
pub(super) const TERM_H: f32 = 260.0;

impl App {
    /// Two sides with a draggable splitter between them (double-click resets to half).
    pub(super) fn split_layout(&mut self, ui: &mut Ui) {
        const GAP: f32 = 6.0;
        let mut full = ui.available_rect_before_wrap();
        if self.features.compare.as_ref().is_some_and(|c| c.inplace) {
            let bar = Rect::from_min_size(full.min, egui::vec2(full.width(), 38.0));
            self.compare_bar(ui, bar);
            full.min.y = bar.bottom();
        }
        let min = (full.width() / 2.0 - GAP).min(260.0);
        let x = (full.left() + full.width() * self.navigation.split_ratio)
            .clamp(full.left() + min, full.right() - min);
        let handle = Rect::from_x_y_ranges(x - GAP / 2.0..=x + GAP / 2.0, full.y_range());
        let resp = ui.interact(
            handle,
            ui.scope_id().with("splitter"),
            Sense::click_and_drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.navigation.split_ratio = ((p.x - full.left()) / full.width()).clamp(0.1, 0.9);
        }
        if resp.double_clicked() {
            self.navigation.split_ratio = 0.5;
        }
        let t = Theme::get(ui.ctx());
        let rects = [
            Rect::from_x_y_ranges(full.left()..=x, full.y_range()),
            Rect::from_x_y_ranges(x + 1.0..=full.right(), full.y_range()),
        ];
        for (s, r) in rects.into_iter().enumerate() {
            let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt(("side-ui", s)));
            child.set_clip_rect(r.intersect(ui.clip_rect()));
            self.side(&mut child, s);
        }
        let stroke = if resp.hovered() || resp.dragged() {
            Stroke::new(2.0, t.accent)
        } else {
            Stroke::new(1.0, t.line)
        };
        ui.painter().vline(x + 0.5, full.y_range(), stroke);
        ui.allocate_rect(full, Sense::hover());
    }
    pub(super) fn classic_layout(&mut self, ui: &mut Ui, t: &Theme) {
        let t = *t;
        Panel::top("tabstrip")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.chrome_bg))
            .show(ui, |ui| self.tab_strip(ui, t.sidebar));
        Panel::top("navrow")
            .exact_size(56.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.surface_bg)
                    .inner_margin(egui::Margin::symmetric(18, 0)),
            )
            .show(ui, |ui| self.nav_row(ui));
        let rail = self.preferences.settings.sidebar_collapsed;
        // The rail is its own panel, so the expanded sidebar keeps the width the user chose.
        let places = if rail {
            Panel::left("places-rail")
                .resizable(false)
                .exact_size(crate::ui::widgets::RAIL_W + 12.0)
        } else {
            Panel::left("places")
                .resizable(true)
                .default_size(t.sidebar)
                .min_size(180.0)
                .max_size(360.0)
        };
        let side = if rail { 6 } else { 10 };
        places
            .show_separator_line(false)
            .frame(Frame::new().fill(t.chrome_bg).inner_margin(egui::Margin {
                left: side,
                right: side,
                top: 12,
                bottom: 10,
            }))
            .show(ui, |ui| self.sidebar(ui));
        if self.features.ops.panel_visible() {
            Panel::bottom("transfers")
                .frame(Frame::new().fill(t.chrome_bg).inner_margin(10))
                .show(ui, |ui| self.transfers_panel(ui));
        }
        if self.features.term_open {
            Panel::bottom("terminal")
                .resizable(true)
                .default_size(TERM_H)
                .min_size(120.0)
                .max_size(ui.max_rect().height() * 0.7)
                .show_separator_line(false)
                .frame(Frame::new().fill(t.surface_bg))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    ui.painter()
                        .hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, t.line));
                    self.terminal_panel(ui);
                });
        }
        if self.features.search.open {
            Panel::right("search-drawer")
                .resizable(true)
                .default_size(crate::search_ui::DRAWER_W)
                .min_size(340.0)
                .max_size(620.0)
                .show_separator_line(false)
                .frame(Frame::new().fill(t.chrome_bg))
                .show(ui, |ui| self.search_drawer(ui));
        }
        CentralPanel::default()
            .frame(Frame::new().fill(t.surface_bg))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter()
                    .hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, t.line));
                ui.painter()
                    .vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0, t.line));
                if self.navigation.split {
                    self.split_layout(ui);
                } else {
                    self.side(ui, 0);
                }
            });
    }

    /// Liquid Glass: floating panels with gaps over the wallpaper; the sidebar runs from the
    /// tab bar down and the navigation row sits over the main sheet only.
    pub(super) fn liquid_layout(&mut self, ui: &mut Ui, t: &Theme) {
        use crate::theme::glass_panel;
        let t = *t;
        let gap = 10;
        Panel::top("tabstrip")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(Frame::new())
            .show(ui, |ui| self.tab_strip(ui, t.sidebar));
        let places = if self.preferences.settings.sidebar_collapsed {
            // The rail: content width plus the glass inset on both sides and the outer gap.
            Panel::left("places-rail")
                .resizable(false)
                .exact_size(crate::ui::widgets::RAIL_W + 16.0 + f32::from(gap))
        } else {
            Panel::left("places")
                .resizable(true)
                .default_size(t.sidebar + 10.0)
                .min_size(190.0)
                .max_size(370.0)
        };
        places
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: 0,
                top: 0,
                bottom: gap,
            }))
            .show(ui, |ui| {
                let r = ui.max_rect();
                glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                let mut c = ui.new_child(UiBuilder::new().max_rect(egui::Rect::from_min_max(
                    r.min + egui::vec2(8.0, 8.0),
                    r.max - egui::vec2(8.0, 8.0),
                )));
                c.set_clip_rect(r.intersect(ui.clip_rect()));
                self.sidebar(&mut c);
                ui.allocate_rect(r, Sense::hover());
            });
        Panel::top("navrow")
            .exact_size(52.0)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: gap,
                top: 0,
                bottom: 2,
            }))
            .show(ui, |ui| self.nav_row(ui));
        if self.features.ops.panel_visible() {
            Panel::bottom("transfers")
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink(10.0)));
                    self.transfers_panel(&mut c);
                    let used = c.min_rect().height() + 20.0;
                    ui.allocate_space(egui::vec2(r.width(), used));
                });
        }
        if self.features.term_open {
            Panel::bottom("terminal")
                .resizable(true)
                .default_size(TERM_H)
                .min_size(120.0)
                .max_size(ui.max_rect().height() * 0.7)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    self.terminal_panel(ui);
                });
        }
        if self.features.search.open {
            Panel::right("search-drawer")
                .resizable(true)
                .default_size(crate::search_ui::DRAWER_W + 10.0)
                .min_size(350.0)
                .max_size(630.0)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    self.search_drawer(ui);
                });
        }
        CentralPanel::default()
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: gap,
                top: 0,
                bottom: gap,
            }))
            .show(ui, |ui| {
                let r = ui.max_rect();
                glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                if self.navigation.split {
                    self.split_layout(ui);
                } else {
                    self.side(ui, 0);
                }
            });
    }
}
