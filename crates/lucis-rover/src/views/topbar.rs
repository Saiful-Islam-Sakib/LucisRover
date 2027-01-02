//! The window's top area from the approved design: the tab strip (with the brand area over the
//! sidebar) and the navigation row (history buttons, breadcrumb address box, filter box). Both
//! show the active side, like Files' dual-pane mode.

use crate::ui::widgets::ButtonRole;
use eframe::egui::{
    self, CornerRadius, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, Vec2,
};
use lucis_rover_core::{
    pane::LoadState,
    path::{breadcrumbs, display_path, resolve_input},
};
use std::path::Path;

use crate::{
    app::App,
    commands::{Cmd, shortcut_text},
    features::search_folders::Star,
    fonts,
    theme::{self, Theme, glyph},
};

/// Drag-and-drop payload for moving tabs.
#[derive(Clone, Copy)]
struct TabDrag {
    side: usize,
    index: usize,
}

enum TabAction {
    Activate(usize),
    Close(usize),
    CloseOthers(usize),
    Duplicate(usize),
    ToOtherSide(usize),
    Move(TabDrag, usize),
    New,
}

impl App {
    // ---- tab strip ------------------------------------------------------------------

    pub(crate) fn tab_strip(&mut self, ui: &mut Ui, sidebar_width: f32) {
        let t = Theme::get(ui.ctx());
        let s = self.navigation.active;
        let full = ui.max_rect();
        crate::chrome::title_area(ui, full);
        crate::chrome::caption_buttons(ui, full);
        // Brand area over the sidebar.
        let brand = Rect::from_x_y_ranges(
            full.left() + 18.0..=full.left() + sidebar_width,
            full.y_range(),
        );
        self.ws_switcher(ui, brand);

        let mut action = None;
        let tabs = &self.navigation.sides[s].tabs;
        let active = tabs.active_index();
        let count = tabs.len();
        let split = self.navigation.split;
        let area = Rect::from_x_y_ranges(
            brand.right() + 12.0..=full.right() - crate::chrome::BUTTONS_W - 8.0,
            full.y_range(),
        );
        let add_w = 36.0;
        let tab_w = ((area.width() - add_w) / count as f32 - 5.0).clamp(60.0, 220.0);
        let mut x = area.left();
        let tab_h = 36.0;
        let liquid = t.liquid.is_some();
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(area)
                .accessibility_role(egui::accesskit::Role::TabList)
                .accessibility_label("Tabs"),
        );
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let ui = &mut child;
        let item_drag = self.navigation.drag.is_some() || self.navigation.external_drag.is_some();
        let mut drop_on = None;
        let mut spring = None;
        for (i, tab) in tabs.iter().enumerate() {
            let rect = if liquid {
                Rect::from_center_size(
                    Pos2::new(x + tab_w / 2.0, area.center().y + 2.0),
                    Vec2::new(tab_w, 32.0),
                )
            } else {
                Rect::from_min_size(Pos2::new(x, area.bottom() - tab_h), Vec2::new(tab_w, tab_h))
            };
            x += tab_w + 5.0;
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("tab", s, tab.id)),
                Sense::click_and_drag(),
            );
            let is_active = i == active;
            crate::accessibility::set_node(
                ui,
                resp.id,
                egui::accesskit::Role::Tab,
                tab.title(),
                Some(is_active),
                None,
            );
            let radius = CornerRadius {
                nw: 7,
                ne: 7,
                sw: 0,
                se: 0,
            };
            if liquid {
                if is_active {
                    theme::glass_panel(ui.painter(), rect, t.card_radius(), &t, 1.3);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, t.card_radius(), t.hover);
                }
            } else if is_active {
                ui.painter().rect_filled(rect, radius, t.surface_bg);
                theme::sheen(ui.painter(), rect, 7.0, &t, 0.7, false);
            } else if resp.hovered() {
                theme::gloss_fill(
                    ui.painter(),
                    rect.shrink2(Vec2::new(0.0, 3.0))
                        .translate(Vec2::new(0.0, -1.0)),
                    6.0,
                    t.hover,
                    &t,
                );
            }
            let loading = matches!(tab.pane.state(), LoadState::Loading)
                || tab
                    .archive
                    .as_ref()
                    .is_some_and(|archive| archive.loading());
            let icon_c = Pos2::new(rect.left() + 20.0, rect.center().y);
            if loading {
                theme::paint_glyph(ui, icon_c, glyph::REFRESH, 13.0, t.muted);
            } else if let Some(g) = tab.path().and_then(crate::network_ui::page_glyph) {
                theme::paint_glyph(ui, icon_c, g, 15.0, t.accent);
            } else {
                theme::paint_glyph(ui, icon_c, glyph::FOLDER_FILL, 15.0, t.folder);
            }
            let show_close = (is_active || resp.hovered()) && (count > 1 || split);
            let close_rect = Rect::from_center_size(
                Pos2::new(rect.right() - 18.0, rect.center().y),
                Vec2::splat(22.0),
            );
            let text_right = if show_close {
                close_rect.left() - 4.0
            } else {
                rect.right() - 12.0
            };
            theme::paint_text(
                ui,
                Rect::from_x_y_ranges(rect.left() + 37.0..=text_right, rect.y_range()),
                &tab.title(),
                FontId::proportional(t.label() - 0.5),
                if is_active { t.text } else { t.muted },
                false,
            );
            let mut close_clicked = false;
            if show_close {
                let cr = ui.interact(
                    close_rect,
                    ui.scope_id().with(("tab-close", s, tab.id)),
                    Sense::click(),
                );
                if cr.hovered() {
                    let r = if liquid { 11 } else { 4 };
                    ui.painter().rect_filled(close_rect, r, t.pressed);
                }
                theme::paint_glyph(ui, close_rect.center(), glyph::CLOSE, 9.0, t.muted);
                close_clicked = cr
                    .on_hover_text(format!(
                        "Close tab ({})",
                        shortcut_text(ui.ctx(), Cmd::CloseTab)
                    ))
                    .accessible_name(format!("Close {} tab", tab.title()))
                    .clicked();
            }
            if item_drag && let Some(p) = tab.path().filter(|p| crate::dragdrop::droppable(p)) {
                crate::dragdrop::target(ui, rect, p, &mut drop_on);
                if i != active && ui.rect_contains_pointer(rect) {
                    spring = Some((tab.id, i));
                }
            }
            resp.dnd_set_drag_payload(TabDrag { side: s, index: i });
            if resp.dnd_hover_payload::<TabDrag>().is_some() {
                ui.painter().vline(
                    rect.left() - 3.0,
                    rect.y_range(),
                    Stroke::new(2.0, t.accent),
                );
            }
            if let Some(from) = resp.dnd_release_payload::<TabDrag>() {
                action = Some(TabAction::Move(*from, i));
            } else if close_clicked || resp.middle_clicked() {
                action = Some(TabAction::Close(i));
            } else if resp.clicked() {
                action = Some(TabAction::Activate(i));
            }
            let tooltip = if let Some(location) =
                tab.archive.as_ref().and_then(|archive| archive.location())
            {
                format!(
                    "{} · /{} (read-only)",
                    display_path(location.container()),
                    location.member()
                )
            } else {
                tab.path().map(display_path).unwrap_or_default()
            };
            let resp = resp.on_hover_text(tooltip);
            resp.context_menu(|ui| {
                if ui.button(theme::mi("Duplicate tab")).clicked() {
                    action = Some(TabAction::Duplicate(i));
                }
                let other = if split {
                    "Move to other pane"
                } else {
                    "Move to new right pane"
                };
                if ui.button(theme::mi(other)).clicked() {
                    action = Some(TabAction::ToOtherSide(i));
                }
                ui.separator();
                if ui
                    .add_enabled(
                        count > 1 || split,
                        egui::Button::new(theme::mi("Close tab")),
                    )
                    .clicked()
                {
                    action = Some(TabAction::Close(i));
                }
                if ui
                    .add_enabled(count > 1, egui::Button::new(theme::mi("Close other tabs")))
                    .clicked()
                {
                    action = Some(TabAction::CloseOthers(i));
                }
            });
        }
        let plus_y = if liquid {
            area.center().y + 2.0
        } else {
            area.bottom() - tab_h / 2.0
        };
        let plus_rect = Rect::from_center_size(Pos2::new(x + 18.0, plus_y), Vec2::new(30.0, 29.0));
        let plus = ui.interact(
            plus_rect,
            ui.scope_id().with(("tab-plus", s)),
            Sense::click(),
        );
        if plus.hovered() {
            theme::gloss_fill(ui.painter(), plus_rect, t.round(5.0, 29.0), t.hover, &t);
        }
        theme::paint_glyph(ui, plus_rect.center(), glyph::ADD, 12.0, t.text);
        if let Some(from) = plus.dnd_release_payload::<TabDrag>() {
            action = Some(TabAction::Move(*from, usize::MAX));
        } else if plus.clicked() {
            action = Some(TabAction::New);
        }
        plus.on_hover_text(format!(
            "New tab ({}). Drop a tab here to move it to the end",
            shortcut_text(ui.ctx(), Cmd::NewTab)
        ))
        .button_role("New tab");
        if drop_on.is_some() {
            self.navigation.drop_hover = drop_on;
        }
        // Resting a dragged item on a tab opens it, so the drop can go further in.
        match (spring, self.navigation.tab_spring) {
            (Some((id, i)), Some((sid, since))) if id == sid => {
                if since.elapsed() >= crate::dragdrop::SPRING_DELAY {
                    self.navigation.sides[s].tabs.activate(i);
                    self.navigation.tab_spring = None;
                } else {
                    ui.ctx()
                        .request_repaint_after(crate::dragdrop::SPRING_DELAY);
                }
            }
            (Some((id, _)), _) => {
                self.navigation.tab_spring = Some((id, std::time::Instant::now()));
                ui.ctx()
                    .request_repaint_after(crate::dragdrop::SPRING_DELAY);
            }
            (None, _) => self.navigation.tab_spring = None,
        }

        let Some(action) = action else { return };
        match action {
            TabAction::Activate(i) => self.navigation.sides[s].tabs.activate(i),
            TabAction::Close(i) => self.close_tab(s, i),
            TabAction::CloseOthers(i) => {
                for j in (0..self.navigation.sides[s].tabs.len())
                    .rev()
                    .filter(|&j| j != i)
                {
                    self.close_tab(s, j);
                }
            }
            TabAction::Duplicate(i) => {
                self.navigation.sides[s].tabs.activate(i);
                self.run(Cmd::NewTab);
            }
            TabAction::ToOtherSide(i) => {
                self.navigation.split = true;
                if self.navigation.sides[s].tabs.len() > 1 {
                    let end = self.navigation.sides[1 - s].tabs.len();
                    self.move_tab((s, i), (1 - s, end));
                } else if let Some(location) = self.navigation.sides[s]
                    .tabs
                    .active()
                    .archive
                    .as_ref()
                    .and_then(|archive| archive.location())
                    .cloned()
                {
                    self.open_archive_tab(1 - s, location, true);
                    self.navigation.active = 1 - s;
                } else if let Some(p) = self.location(s) {
                    self.open_tab(1 - s, p, true);
                    self.navigation.active = 1 - s;
                }
            }
            TabAction::Move(from, to) => {
                let to = if to == usize::MAX {
                    self.navigation.sides[s].tabs.len() - usize::from(from.side == s)
                } else {
                    to
                };
                self.move_tab((from.side, from.index), (s, to));
            }
            TabAction::New => self.run(Cmd::NewTab),
        }
    }

    // ---- navigation row -------------------------------------------------------------

    pub(crate) fn nav_row(&mut self, ui: &mut Ui) {
        let t = Theme::get(ui.ctx());
        let s = self.navigation.active;
        let full = ui.max_rect();
        let narrow = full.width() < 760.0;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let slot = theme::GlassSlot::begin(ui);
            let pane = self.pane(s);
            let archive = self.navigation.sides[s].tabs.active().archive.as_ref();
            let h = pane.history();
            let mut jump_back = None;
            let mut jump_fwd = None;
            let back = theme::icon_button(
                ui,
                glyph::BACK,
                archive.map_or(h.can_go_back(), |archive| archive.can_back()),
            )
            .on_hover_text("Back (Alt+Left). Right-click for history")
            .accessible_name("Back");
            back.context_menu(|ui| {
                for (i, p) in h.back_entries().enumerate().take(20) {
                    if ui.button(display_path(p)).clicked() {
                        jump_back = Some(i + 1);
                    }
                }
            });
            let fwd = theme::icon_button(
                ui,
                glyph::FORWARD,
                archive.map_or(h.can_go_forward(), |archive| archive.can_forward()),
            )
            .on_hover_text("Forward (Alt+Right). Right-click for history")
            .accessible_name("Forward");
            fwd.context_menu(|ui| {
                for (i, p) in h.forward_entries().enumerate().take(20) {
                    if ui.button(display_path(p)).clicked() {
                        jump_fwd = Some(i + 1);
                    }
                }
            });
            let up = theme::icon_button(ui, glyph::UP, archive.is_some() || pane.can_go_up())
                .on_hover_text("Up to parent folder (Alt+Up)")
                .accessible_name("Up to parent folder");
            let refresh = theme::icon_button(ui, glyph::REFRESH, true)
                .on_hover_text("Refresh (F5)")
                .accessible_name("Refresh");
            slot.end_pill(ui, 38.0, 1.0);
            if back.clicked() {
                self.dispatch_back(s, Cmd::Back);
            } else if let Some(n) = jump_back {
                self.pane_mut(s).back(n);
            } else if fwd.clicked() {
                self.dispatch_forward(s, Cmd::Forward);
            } else if let Some(n) = jump_fwd {
                self.pane_mut(s).forward(n);
            } else if up.clicked() {
                self.dispatch_up(s, Cmd::Up);
            } else if refresh.clicked() {
                self.dispatch_refresh(s, Cmd::Refresh);
            }
            ui.add_space(12.0);
            let widths = nav_widths(ui.available_width(), narrow);
            self.address_box(ui, s, widths.address, &t);
            ui.add_space(14.0);
            if self.navigation.sides[s].tabs.active().archive.is_some() {
                ui.add_sized(
                    [widths.search, 34.0],
                    egui::Label::new("Archive · read-only"),
                );
            } else {
                self.filter_box(ui, s, widths.search, &t);
            }
            if !widths.tools {
                return;
            }
            ui.add_space(8.0);
            let slot = theme::GlassSlot::begin(ui);
            self.activity_button(ui);
            let content = theme::icon_button(ui, glyph::SEARCH_CONTENT, true)
                .on_hover_text(format!(
                    "Search inside files ({})",
                    shortcut_text(ui.ctx(), Cmd::Search)
                ))
                .accessible_name("Search inside files");
            let palette = theme::icon_button(ui, glyph::COMMANDS, true)
                .on_hover_text(format!(
                    "Command palette: run any command by name ({})",
                    shortcut_text(ui.ctx(), Cmd::CommandPalette)
                ))
                .accessible_name("Command palette");
            slot.end_pill(ui, 38.0, 1.0);
            if content.clicked() {
                self.run(Cmd::Search);
            } else if palette.clicked() {
                self.run(Cmd::CommandPalette);
            }
        });
    }

    fn address_box(&mut self, ui: &mut Ui, s: usize, width: f32, t: &Theme) {
        let (rect, bg) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
        let editing = self.navigation.sides[s].address.is_some();
        field_frame(ui, rect, editing, t);
        if let Some(text) = &mut self.navigation.sides[s].address {
            let inner = rect.shrink2(Vec2::new(12.0, 0.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
            let resp = child.centered_and_justified(|ui| {
                ui.add(
                    TextEdit::singleline(text)
                        .id_salt(("address", s))
                        .frame(egui::Frame::NONE)
                        .align(egui::Align2::LEFT_CENTER)
                        .desired_width(inner.width()),
                )
            });
            let resp = resp.inner.accessible_name("Address");
            if std::mem::take(&mut self.navigation.sides[s].focus_address) {
                resp.request_focus();
                // Like Explorer: the whole path is selected, so typing replaces it.
                if let Some(mut st) = TextEdit::load_state(ui.ctx(), resp.id) {
                    let n = text.chars().count();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(n),
                    )));
                    st.store(ui.ctx(), resp.id);
                }
            }
            if resp.lost_focus() {
                let text = self.navigation.sides[s].address.take().unwrap_or_default();
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    match resolve_input(&text, self.current(s).as_deref()) {
                        Ok(p) => self.navigate(s, p),
                        Err(e) => self.notify(e),
                    }
                }
            }
            return;
        }

        if let Some(location) = self.navigation.sides[s]
            .tabs
            .active()
            .archive
            .as_ref()
            .and_then(|archive| archive.location())
        {
            let text = format!(
                "{}  ·  /{}",
                display_path(location.container()),
                location.member()
            );
            let inner = rect.shrink2(Vec2::new(12.0, 0.0));
            let galley = theme::galley(
                ui,
                &text,
                FontId::proportional(t.font - 0.5),
                t.text,
                inner.width(),
            );
            ui.painter().galley(
                Pos2::new(inner.left(), inner.center().y - galley.size().y / 2.0),
                galley,
                t.text,
            );
            if bg
                .on_hover_text(
                    "Read-only archive location. Ctrl+L navigates to a filesystem folder.",
                )
                .clicked()
            {
                self.begin_address_edit(s);
            }
            return;
        }
        let cur = self.location(s);
        let fav = self.is_bookmarked(cur.as_deref());
        // Pin star at the right edge, like a browser's bookmark star.
        let star_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 19.0, rect.center().y),
            Vec2::splat(26.0),
        );
        let star = ui.interact(
            star_rect,
            ui.scope_id().with(("pin-star", s)),
            Sense::click(),
        );
        self.presentation.star_rect = star_rect;
        if star.hovered() {
            theme::gloss_fill(ui.painter(), star_rect, t.round(4.0, 26.0), t.hover, t);
        }
        theme::paint_glyph(
            ui,
            star_rect.center(),
            if fav { glyph::STAR_FILLED } else { glyph::STAR },
            13.0,
            if fav { t.accent } else { t.faint },
        );
        let star_clicked = star
            .on_hover_text(format!(
                "{} ({})",
                if fav {
                    "Edit this bookmark"
                } else {
                    "Bookmark this location"
                },
                shortcut_text(ui.ctx(), Cmd::ToggleFavorite)
            ))
            .button_role(if fav {
                "Edit this bookmark"
            } else {
                "Bookmark this location"
            })
            .clicked();

        let crumbs = cur.as_deref().map(breadcrumbs).unwrap_or_default();
        let font = FontId::proportional(t.font - 0.5);
        let bold = FontId::new(t.font - 0.5, fonts::semibold());
        let avail =
            Rect::from_x_y_ranges(rect.left() + 34.0..=star_rect.left() - 6.0, rect.y_range());
        theme::paint_glyph(
            ui,
            Pos2::new(rect.left() + 18.0, rect.center().y),
            match cur.as_deref() {
                Some(p) if lucis_rover_core::path::is_this_pc(p) => glyph::PC,
                Some(p) if lucis_rover_core::path::is_network(p) => glyph::NETWORK,
                Some(p) if lucis_rover_core::path::is_recycle_bin(p) => glyph::DELETE,
                Some(p) if lucis_rover_core::path::server_of(p).is_some() => glyph::SERVER,
                Some(p) if p.parent().is_none() => glyph::DRIVE,
                _ => glyph::FOLDER,
            },
            14.0,
            t.muted,
        );
        // Lay out from the deepest folder back, so long paths keep the current folder visible.
        let galleys: Vec<_> = crumbs
            .iter()
            .enumerate()
            .map(|(i, (label, _))| {
                let font = if i + 1 == crumbs.len() { &bold } else { &font };
                theme::galley(ui, label, font.clone(), t.text, 260.0)
            })
            .collect();
        let widths: Vec<f32> = galleys.iter().map(|g| g.size().x).collect();
        let fit = fit_crumbs(&widths, avail.width());
        let truncated = fit.truncated;
        let mut items: Vec<_> = galleys
            .into_iter()
            .zip(&crumbs)
            .enumerate()
            .skip(fit.first)
            .map(|(i, (g, (_, path)))| (i, g, path.clone()))
            .collect();
        if let (Some(max), Some(last)) = (fit.last_max, items.last_mut()) {
            // Even the current folder alone is too wide: shorten its name instead of running
            // under the bookmark star.
            last.1 = theme::galley(ui, &crumbs[last.0].0, bold.clone(), t.text, max);
        }
        let sep_w = CRUMB_GAP + CRUMB_CHEVRON;
        let mut x = avail.left();
        let mut target = None;
        let mut new_tab = None;
        let item_drag = self.navigation.drag.is_some() || self.navigation.external_drag.is_some();
        let mut drop_on = None;
        if truncated {
            theme::paint_text(
                ui,
                Rect::from_x_y_ranges(x..=x + 16.0, rect.y_range()),
                "…",
                font.clone(),
                t.muted,
                false,
            );
            x += 18.0;
        }
        let first_shown = items.first().map(|(i, ..)| *i).unwrap_or(0);
        for (i, g, path) in items {
            if i > 0 && (i > first_shown || truncated) {
                theme::paint_glyph(
                    ui,
                    Pos2::new(x + sep_w / 2.0 - 4.0, rect.center().y + 1.0),
                    glyph::CHEVRON_RIGHT,
                    9.0,
                    t.faint,
                );
                x += sep_w - 8.0;
            }
            let w = g.size().x + 10.0;
            let r = Rect::from_x_y_ranges(x..=x + w, rect.top() + 4.0..=rect.bottom() - 4.0);
            let resp = ui.interact(r, ui.scope_id().with(("crumb", s, i)), Sense::click());
            if item_drag && crate::dragdrop::droppable(&path) {
                crate::dragdrop::target(ui, r, &path, &mut drop_on);
            }
            if resp.hovered() {
                theme::gloss_fill(ui.painter(), r, t.round(4.0, r.height()), t.hover, t);
            }
            let y = rect.center().y - g.size().y / 2.0;
            ui.painter().galley(Pos2::new(x + 5.0, y), g, t.text);
            let resp = resp
                .on_hover_text(display_path(&path))
                .button_role(format!("Open {}", display_path(&path)));
            if resp.middle_clicked() {
                new_tab = Some(path);
            } else if resp.clicked() {
                target = Some(path);
            }
            x += w + 8.0;
        }
        if drop_on.is_some() {
            self.navigation.drop_hover = drop_on;
        }
        let edit = bg.clicked();
        bg.on_hover_text(
            "Click to type a path (Ctrl+L). Middle-click a folder to open it in a new tab",
        )
        .button_role("Type a path");
        if star_clicked {
            self.navigation.active = s;
            self.run(Cmd::ToggleFavorite);
        } else if let Some(p) = target {
            self.navigate(s, p);
        } else if let Some(p) = new_tab {
            self.open_tab(s, p, false);
        } else if edit {
            self.begin_address_edit(s);
        }
    }

    /// The search box: finds matches in this folder and all subfolders as you type (instantly
    /// from the file-name index where available) and lists them in the file list.
    fn filter_box(&mut self, ui: &mut Ui, s: usize, width: f32, t: &Theme) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
        let focused = self.navigation.sides[s].filter_had_focus;
        field_frame(ui, rect, focused, t);
        let tab = self.navigation.sides[s].tabs.active();
        let busy = tab.search.busy_after();
        let has_text = !tab.search.text.is_empty();
        // Typing here searches the folder, not the Search in files results on show.
        let folder = if tab.search.files.is_some() {
            tab.folder_title()
        } else {
            tab.title()
        };
        let icon = Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Vec2::splat(24.0),
        );
        theme::paint_glyph(ui, icon.center(), glyph::SEARCH, 13.0, t.muted);
        let index_note = self.index_note();
        ui.interact(icon, ui.scope_id().with(("search-help", s)), Sense::hover())
            .on_hover_ui(|ui| {
                ui.label(egui::RichText::new("Search syntax").strong());
                egui::Grid::new("syntax")
                    .spacing([16.0, 2.0])
                    .show(ui, |ui| {
                        for (example, meaning) in crate::boxsearch::SYNTAX {
                            ui.label(egui::RichText::new(*example).monospace());
                            ui.label(*meaning);
                            ui.end_row();
                        }
                    });
                ui.add_space(4.0);
                ui.label(egui::RichText::new(index_note).small().weak());
            });
        // Right edge while there is text: clear (×), then the save star, then a busy ring, each
        // in a place kept free so nothing moves.
        let clear_btn = Rect::from_center_size(
            Pos2::new(rect.right() - 18.0, rect.center().y),
            Vec2::splat(26.0),
        );
        let star_btn = clear_btn.translate(Vec2::new(-26.0, 0.0));
        let trailing = |ui: &mut Ui, r: Rect, id: &str, g: char, size: f32, color| {
            let resp = ui.interact(r, ui.scope_id().with((id, s)), Sense::click());
            if resp.hovered() {
                theme::gloss_fill(ui.painter(), r, t.round(4.0, 26.0), t.hover, t);
            }
            theme::paint_glyph(ui, r.center(), g, size, color);
            resp
        };
        let cleared = has_text
            && trailing(ui, clear_btn, "search-clear", glyph::CLOSE, 10.0, t.muted)
                .on_hover_text("Clear search (Esc)")
                .button_role("Clear search")
                .clicked();
        let star = (has_text && tab.pane.is_results()).then(|| {
            let folder = tab.pane.current().unwrap_or(Path::new(""));
            self.features.search_folders.star(
                folder,
                tab.search.text.trim(),
                tab.search.label.as_deref(),
            )
        });
        let save = match star {
            Some(Star::Save) => trailing(ui, star_btn, "search-star", glyph::STAR, 13.0, t.faint)
                .on_hover_text("Save search to the sidebar")
                .button_role("Save search")
                .clicked(),
            Some(Star::Saved(name)) => {
                trailing(
                    ui,
                    star_btn,
                    "search-star",
                    glyph::STAR_FILLED,
                    13.0,
                    t.accent,
                )
                .on_hover_text(format!("Saved as \"{name}\""))
                .button_role("Saved search");
                false
            }
            None => false,
        };
        let ring = Rect::from_center_size(
            Pos2::new(star_btn.left() - 9.0, rect.center().y),
            Vec2::splat(14.0),
        );
        let shown = crate::ui::widgets::busy_fade(ui, ui.scope_id().with(("search-busy", s)), busy);
        if shown > 0.0 {
            let mut faded = ui.new_child(UiBuilder::new().max_rect(ring));
            faded.multiply_opacity(shown);
            crate::ui::widgets::paint_ring(&faded, ring);
        }
        let right = if has_text {
            ring.left() - 4.0
        } else {
            rect.right() - 10.0
        };
        let inner = Rect::from_x_y_ranges(rect.left() + 34.0..=right, rect.y_range());
        // Esc in the box clears it. Checked before the TextEdit, which consumes Esc,
        // using whether the box had focus last frame.
        let esc = focused && ui.input(|i| i.key_pressed(Key::Escape));
        let hint = format!("Search {folder} ({})", shortcut_text(ui.ctx(), Cmd::Filter));
        let mut text = std::mem::take(&mut self.navigation.sides[s].tabs.active_mut().search.text);
        let before = text.clone();
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        let resp = child
            .centered_and_justified(|ui| {
                ui.add(
                    TextEdit::singleline(&mut text)
                        .id_salt(("filter", s))
                        .frame(egui::Frame::NONE)
                        .align(egui::Align2::LEFT_CENTER)
                        .hint_text(hint)
                        .desired_width(inner.width()),
                )
            })
            .inner
            .accessible_name("Search this folder and subfolders");
        if std::mem::take(&mut self.navigation.sides[s].focus_filter) {
            resp.request_focus();
        }
        // `resp.has_focus()` is unreliable for TextEdit in egui 0.38; ask memory directly.
        self.navigation.sides[s].filter_had_focus = ui.memory(|m| m.has_focus(resp.id));
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let tab = self.navigation.sides[s].tabs.active_mut();
        tab.search.text = text;
        if esc || cleared {
            tab.search.clear();
            resp.surrender_focus();
        } else if tab.search.text != before {
            tab.search.edited();
        }
        if enter {
            tab.search.now();
            if tab.pane.cursor_pos().is_none() && !tab.pane.is_empty() {
                tab.pane.cursor_to(0, false, false);
            }
        }
        if save {
            self.save_search_dialog(s);
        }
    }

    /// One line about the file-name index, for the search help.
    fn index_note(&self) -> String {
        use crate::index_svc::Phase;
        let Some(shared) = self.services.index.shared() else {
            return "The file-name index is off (Settings › Search), so searches scan folders."
                .into();
        };
        let items = match shared.try_read() {
            Ok(index) => index.map_or(0, |index| index.len()),
            Err(error) => return error,
        };
        if let Phase::Failed(error) = shared.phase() {
            return format!("File-name indexing failed: {error}. Cached results may be stale.");
        }
        if let Some(note) = shared.note() {
            return note;
        }
        let n = crate::boxsearch::thousands(items);
        match shared.phase() {
            Phase::Scanning => {
                format!("Indexing… {n} items so far; folders are scanned meanwhile.")
            }
            Phase::Ready => format!("{n} items indexed: fixed drives search instantly."),
            Phase::Refreshing => format!("{n} items indexed (refreshing)."),
            Phase::Loading => "Loading the file-name index…".into(),
            Phase::Failed(error) => {
                format!("File-name indexing failed: {error}. Cached results may be stale.")
            }
        }
    }
}

const ADDRESS_MIN: f32 = 120.0;
const SEARCH_MIN: f32 = 100.0;
/// The 8-point gap, the item spacing and the three-button pill (32 each, spacing and padding).
const TOOLS_W: f32 = 114.0;
/// The item spacing before the address and the search box, and the 14-point gap between them.
const FIELD_GAPS: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct NavWidths {
    address: f32,
    search: f32,
    /// False when the row is too narrow for the content-search and palette buttons; both stay
    /// available through their shortcuts and the command palette.
    tools: bool,
}

/// Splits the space after the history buttons so nothing runs past the right edge: the search
/// box shrinks first, then the two tool buttons are left out, then the address box gives way.
fn nav_widths(available: f32, narrow: bool) -> NavWidths {
    let preferred = if narrow { 150.0 } else { 244.0 };
    let tools = available >= ADDRESS_MIN + SEARCH_MIN + TOOLS_W + FIELD_GAPS;
    let rest = (available - FIELD_GAPS - if tools { TOOLS_W } else { 0.0 }).max(0.0);
    let search = (rest - ADDRESS_MIN)
        .min(preferred)
        .max(SEARCH_MIN.min(rest * 0.45));
    NavWidths {
        address: rest - search,
        search,
        tools,
    }
}

/// The address and search field background: a glass pill with Liquid Glass, otherwise a
/// rounded box; the accent border shows focus.
/// Breadcrumb spacing, as drawn: padding around a label, the gap after it, the chevron before
/// it and the leading "…" when outer folders are hidden.
const CRUMB_PAD: f32 = 10.0;
const CRUMB_GAP: f32 = 8.0;
const CRUMB_CHEVRON: f32 = 14.0;
const CRUMB_ELLIPSIS: f32 = 18.0;

/// Which breadcrumbs fit: the first one shown, whether outer ones are hidden behind "…", and a
/// maximum label width for the deepest one when even it alone does not fit.
#[derive(Debug, PartialEq)]
struct CrumbFit {
    first: usize,
    truncated: bool,
    last_max: Option<f32>,
}

/// Width taken by the breadcrumbs from `first` to the end, label widths given in `widths`.
fn crumb_span(widths: &[f32], first: usize) -> f32 {
    let truncated = first > 0;
    let mut x = if truncated { CRUMB_ELLIPSIS } else { 0.0 };
    for (k, w) in widths.iter().enumerate().skip(first) {
        if k > 0 && (k > first || truncated) {
            x += CRUMB_CHEVRON;
        }
        x += w + CRUMB_PAD;
        if k + 1 < widths.len() {
            x += CRUMB_GAP;
        }
    }
    x
}

/// Keeps as many breadcrumbs as fit in `avail` points, from the deepest folder back. When even
/// the current folder does not fit, it is shown alone, without the "…" marker, and shortened.
fn fit_crumbs(widths: &[f32], avail: f32) -> CrumbFit {
    let Some(last) = widths.len().checked_sub(1) else {
        return CrumbFit {
            first: 0,
            truncated: false,
            last_max: None,
        };
    };
    let mut first = last;
    while first > 0 && crumb_span(widths, first - 1) <= avail {
        first -= 1;
    }
    if crumb_span(widths, first) > avail {
        return CrumbFit {
            first: last,
            truncated: false,
            last_max: Some((avail - CRUMB_PAD).max(0.0)),
        };
    }
    CrumbFit {
        first,
        truncated: first > 0,
        last_max: None,
    }
}

fn field_frame(ui: &Ui, rect: Rect, focused: bool, t: &Theme) {
    if t.liquid.is_some() {
        let r = t.card_radius().min(rect.height() / 2.0);
        theme::glass_panel(ui.painter(), rect, r, t, 1.0);
        if focused {
            ui.painter()
                .rect_stroke(rect, r, Stroke::new(1.5, t.accent), StrokeKind::Inside);
        }
    } else {
        let border = if focused { t.accent } else { t.line };
        ui.painter().rect(
            rect,
            6,
            t.surface,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(w: NavWidths) -> f32 {
        w.address + w.search + FIELD_GAPS + if w.tools { TOOLS_W } else { 0.0 }
    }

    #[test]
    fn the_navigation_row_never_runs_past_its_space() {
        for available in (0..=1400).step_by(5).map(|w| w as f32) {
            for narrow in [false, true] {
                let w = nav_widths(available, narrow);
                assert!(
                    total(w) <= available.max(FIELD_GAPS) + 0.01,
                    "{available} {narrow}: {w:?}"
                );
                assert!(w.address >= 0.0 && w.search >= 0.0, "{available}: {w:?}");
            }
        }
    }

    #[test]
    fn wide_rows_keep_every_control_and_narrow_rows_drop_the_tool_buttons_first() {
        let wide = nav_widths(900.0, false);
        assert!(wide.tools);
        assert_eq!(wide.search, 244.0);
        assert_eq!(wide.address, 900.0 - 244.0 - TOOLS_W - FIELD_GAPS);

        // About what is left at the 640-point minimum window with the sidebar open.
        let minimum = nav_widths(245.0, true);
        assert!(!minimum.tools);
        assert_eq!(minimum.address, ADDRESS_MIN);
        assert!(minimum.search >= SEARCH_MIN);

        let roomy = nav_widths(ADDRESS_MIN + SEARCH_MIN + TOOLS_W + FIELD_GAPS, true);
        assert!(roomy.tools);
        assert_eq!((roomy.address, roomy.search), (ADDRESS_MIN, SEARCH_MIN));
    }

    #[test]
    fn breadcrumbs_that_fit_are_all_shown() {
        let fit = fit_crumbs(&[20.0, 30.0, 40.0], 500.0);
        assert_eq!(
            fit,
            CrumbFit {
                first: 0,
                truncated: false,
                last_max: None
            }
        );
    }

    #[test]
    fn outer_breadcrumbs_hide_behind_an_ellipsis_that_is_counted() {
        // 3 crumbs of 50: all = 3*(50+10) + 2*8 + 2*14 = 224; the last two behind "…" =
        // 18 + 14 + 60 + 8 + 14 + 60 = 174.
        assert_eq!(crumb_span(&[50.0; 3], 0), 224.0);
        assert_eq!(crumb_span(&[50.0; 3], 1), 174.0);
        let fit = fit_crumbs(&[50.0; 3], 200.0);
        assert_eq!(
            fit,
            CrumbFit {
                first: 1,
                truncated: true,
                last_max: None
            }
        );
        // Without counting the ellipsis, 164 points looked enough for two crumbs.
        assert_eq!(fit_crumbs(&[50.0; 3], 164.0).first, 2);
    }

    #[test]
    fn a_current_folder_wider_than_the_box_is_shortened_not_overflowed() {
        // Deepest crumb alone after "…": 18 + 14 + 80 + 10 = 122 > 60, so it is shown alone,
        // without the marker that would leave its name no room, and shortened to 60 - 10.
        let fit = fit_crumbs(&[30.0, 80.0], 60.0);
        assert_eq!(
            fit,
            CrumbFit {
                first: 1,
                truncated: false,
                last_max: Some(50.0)
            }
        );
        // A single crumb (a drive root) only loses its padding.
        assert_eq!(fit_crumbs(&[80.0], 50.0).last_max, Some(40.0));
        assert_eq!(fit_crumbs(&[], 50.0).last_max, None);
    }
}
