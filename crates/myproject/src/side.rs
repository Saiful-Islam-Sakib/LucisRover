//! Rendering of one side (pane): tab bar, toolbar with address bar, file table, status line.

use std::{path::Path, time::SystemTime};

use eframe::egui::{
    self, Align, Button, CentralPanel, Label, Layout, Panel, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui,
};
use egui_extras::{Column, TableBuilder};
use myproject_core::{
    error::FsErrorKind,
    format::format_size,
    pane::LoadState,
    path::{breadcrumbs, display_path, resolve_input},
    sort::SortKey,
};

use crate::{
    app::{App, NOTICE_TIME, ROW_HEIGHT},
    commands::{Cmd, shortcut_text},
    design::{ACCENT, BORDER, CANVAS, MUTED, SURFACE},
    icons::{self, Icon},
};

const MAX_TAB_TITLE: usize = 28;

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

enum RowAction {
    Click { pos: usize, ctrl: bool, shift: bool },
    Activate(usize),
    Secondary(usize),
    NewTab(usize),
}

fn short(title: String) -> String {
    if title.chars().count() > MAX_TAB_TITLE {
        let cut: String = title.chars().take(MAX_TAB_TITLE - 1).collect();
        format!("{cut}…")
    } else {
        title
    }
}

impl App {
    pub(crate) fn side(&mut self, ui: &mut Ui, s: usize) {
        self.sides[s].rect = ui.max_rect();
        Panel::top(("tabs", s)).show(ui, |ui| self.tab_bar(ui, s));
        Panel::top(("toolbar", s)).show(ui, |ui| self.toolbar(ui, s));
        Panel::bottom(("status", s)).show(ui, |ui| self.status_bar(ui, s));
        CentralPanel::default().show(ui, |ui| self.content(ui, s));
        if self.split && self.active == s {
            let r = self.sides[s].rect;
            ui.painter().hline(
                r.x_range(),
                r.top() + 1.0,
                Stroke::new(2.0, ui.visuals().selection.bg_fill),
            );
        }
    }

    // ---- tabs ---------------------------------------------------------------

    fn tab_bar(&mut self, ui: &mut Ui, s: usize) {
        let mut action = None;
        let tabs = &self.sides[s].tabs;
        let active = tabs.active_index();
        let count = tabs.len();
        let split = self.split;
        ScrollArea::horizontal()
            .id_salt(("tab-scroll", s))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, tab) in tabs.iter().enumerate() {
                        let loading = matches!(tab.pane.state(), LoadState::Loading);
                        let title = short(tab.title());
                        let label = if loading {
                            format!("⟳ {title}")
                        } else {
                            title
                        };
                        let resp = ui
                            .add(
                                Button::selectable(i == active, label)
                                    .sense(Sense::click_and_drag()),
                            )
                            .on_hover_text(tab.path().map(display_path).unwrap_or_default());
                        resp.dnd_set_drag_payload(TabDrag { side: s, index: i });
                        if resp.dnd_hover_payload::<TabDrag>().is_some() {
                            let r = resp.rect;
                            ui.painter().vline(
                                r.left() - 2.0,
                                r.y_range(),
                                Stroke::new(2.0, ui.visuals().selection.bg_fill),
                            );
                        }
                        if let Some(from) = resp.dnd_release_payload::<TabDrag>() {
                            action = Some(TabAction::Move(*from, i));
                        } else if resp.middle_clicked() {
                            action = Some(TabAction::Close(i));
                        } else if resp.clicked() {
                            action = Some(TabAction::Activate(i));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Duplicate tab").clicked() {
                                action = Some(TabAction::Duplicate(i));
                            }
                            let other = if split {
                                "Move to other pane"
                            } else {
                                "Move to new right pane"
                            };
                            if ui.button(other).clicked() {
                                action = Some(TabAction::ToOtherSide(i));
                            }
                            ui.separator();
                            if ui
                                .add_enabled(count > 1 || split, Button::new("Close tab"))
                                .clicked()
                            {
                                action = Some(TabAction::Close(i));
                            }
                            if ui
                                .add_enabled(count > 1, Button::new("Close other tabs"))
                                .clicked()
                            {
                                action = Some(TabAction::CloseOthers(i));
                            }
                        });
                        if i == active
                            && (count > 1 || split)
                            && ui
                                .small_button("×")
                                .on_hover_text(format!(
                                    "Close tab ({})",
                                    shortcut_text(ui.ctx(), Cmd::CloseTab)
                                ))
                                .clicked()
                        {
                            action = Some(TabAction::Close(i));
                        }
                    }
                    let plus = ui
                        .add(Button::new("+").sense(Sense::click_and_drag()))
                        .on_hover_text(format!(
                            "New tab ({}). Drop a tab here to move it to the end",
                            shortcut_text(ui.ctx(), Cmd::NewTab)
                        ));
                    if let Some(from) = plus.dnd_release_payload::<TabDrag>() {
                        action = Some(TabAction::Move(*from, usize::MAX));
                    } else if plus.clicked() {
                        action = Some(TabAction::New);
                    }
                });
            });
        let Some(action) = action else { return };
        self.active = s;
        match action {
            TabAction::Activate(i) => self.sides[s].tabs.activate(i),
            TabAction::Close(i) => self.close_tab(s, i),
            TabAction::CloseOthers(i) => {
                for j in (0..self.sides[s].tabs.len()).rev().filter(|&j| j != i) {
                    self.close_tab(s, j);
                }
            }
            TabAction::Duplicate(i) => {
                self.sides[s].tabs.activate(i);
                self.run(Cmd::NewTab);
            }
            TabAction::ToOtherSide(i) => {
                self.split = true;
                if self.sides[s].tabs.len() > 1 {
                    let end = self.sides[1 - s].tabs.len();
                    self.move_tab((s, i), (1 - s, end));
                } else if let Some(p) = self.current(s) {
                    self.open_tab(1 - s, p, true);
                    self.active = 1 - s;
                }
            }
            TabAction::Move(from, to) => {
                let to = if to == usize::MAX {
                    self.sides[s].tabs.len() - usize::from(from.side == s)
                } else {
                    to
                };
                // A side's only tab can't leave it; dropping it elsewhere copies the folder instead.
                if from.side != s && self.sides[from.side].tabs.len() == 1 {
                    if let Some(p) = self.current(from.side) {
                        let tab = self.make_tab(p, false);
                        self.sides[s].tabs.insert(to, tab, true);
                    }
                } else {
                    self.move_tab((from.side, from.index), (s, to));
                }
            }
            TabAction::New => self.run(Cmd::NewTab),
        }
    }

    // ---- toolbar ------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut Ui, s: usize) {
        let compact = ui.available_width() < 520.0;
        let narrow = ui.available_width() < 250.0;
        let history = self.pane(s).history();
        let can_back = history.can_go_back();
        let can_forward = history.can_go_forward();
        let back_entries: Vec<_> = history
            .back_entries()
            .take(20)
            .map(Path::to_path_buf)
            .collect();
        let forward_entries: Vec<_> = history
            .forward_entries()
            .take(20)
            .map(Path::to_path_buf)
            .collect();
        let can_up = self.pane(s).can_go_up();
        let current = self.current(s);
        let favorite = self.is_favorite(current.as_deref());
        let mut back_steps = None;
        let mut forward_steps = None;
        let mut go_forward = false;
        let mut go_up = false;
        let mut refresh_now = false;
        let mut back_to = None;
        let mut forward_to = None;
        let mut new_folder = false;
        let mut search = false;
        let mut terminal = false;
        let mut toggle_favorite = false;

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let back = icons::button(
                ui,
                Icon::Back,
                "Back (Alt+Left). Right-click for history",
                can_back,
            );
            back.context_menu(|ui| {
                for (i, p) in back_entries.iter().enumerate() {
                    if ui.button(display_path(p)).clicked() {
                        back_to = Some(i + 1);
                    }
                }
            });
            if !narrow {
                let fwd = icons::button(
                    ui,
                    Icon::Forward,
                    "Forward (Alt+Right). Right-click for history",
                    can_forward,
                );
                fwd.context_menu(|ui| {
                    for (i, p) in forward_entries.iter().enumerate() {
                        if ui.button(display_path(p)).clicked() {
                            forward_to = Some(i + 1);
                        }
                    }
                });
                go_forward = fwd.clicked();
            }
            let up = icons::button(ui, Icon::Up, "Up one folder (Alt+Up)", can_up);
            let refresh = icons::button(ui, Icon::Refresh, "Refresh (F5)", true);
            if !compact {
                let star = icons::button(
                    ui,
                    Icon::Star,
                    if favorite {
                        "Unpin from Favorites"
                    } else {
                        "Pin to Favorites (Ctrl+D)"
                    },
                    current.is_some(),
                );
                let term =
                    icons::button(ui, Icon::Terminal, "Open terminal here", current.is_some());
                toggle_favorite = star.clicked();
                terminal = term.clicked();
            }
            ui.add_space(4.0);
            let address_width = ui.available_width().max(70.0);
            self.address_bar(ui, s, address_width);

            if back.clicked() {
                back_steps = Some(1);
            } else if let Some(n) = back_to {
                back_steps = Some(n);
            } else if go_forward {
                forward_steps = Some(1);
            } else if let Some(n) = forward_to {
                forward_steps = Some(n);
            } else if up.clicked() {
                go_up = true;
            } else if refresh.clicked() {
                refresh_now = true;
            }
        });
        let pane = self.pane_mut(s);
        if let Some(n) = back_steps {
            pane.back(n);
        } else if let Some(n) = forward_steps {
            pane.forward(n);
        } else if go_up {
            pane.up();
        } else if refresh_now {
            pane.refresh();
        }
        if toggle_favorite {
            self.active = s;
            self.run(Cmd::ToggleFavorite);
        }
        if terminal {
            self.active = s;
            self.run(Cmd::Terminal);
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let new_folder_clicked = if narrow {
                icons::button(ui, Icon::NewFolder, "New folder", true).clicked()
            } else {
                icons::labeled_button(ui, Icon::NewFolder, "New folder").clicked()
            };
            if new_folder_clicked {
                new_folder = true;
            }
            let search_clicked = if compact {
                icons::button(ui, Icon::Search, "Search", true).clicked()
            } else {
                icons::labeled_button(ui, Icon::Search, "Search").clicked()
            };
            if search_clicked {
                search = true;
            }
            ui.separator();
            let filter_width = ui.available_width().clamp(0.0, 280.0);
            if filter_width < 100.0 {
                ui.add_space(filter_width);
                return;
            }
            let mut filter = self.pane(s).filter().to_owned();
            // Esc in the filter box clears it. Checked before the TextEdit, which consumes Esc,
            // using whether the box had focus last frame.
            let esc =
                self.sides[s].filter_had_focus && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let resp = ui.add(
                TextEdit::singleline(&mut filter)
                    .id_salt(("filter", s))
                    .hint_text("Filter this folder (Ctrl+F)")
                    .desired_width(filter_width),
            );
            if std::mem::take(&mut self.sides[s].focus_filter) {
                resp.request_focus();
            }
            // `resp.has_focus()` is unreliable for TextEdit in egui 0.38; ask memory directly.
            self.sides[s].filter_had_focus = ui.memory(|m| m.has_focus(resp.id));
            if esc {
                filter.clear();
                resp.surrender_focus();
            }
            {
                let pane = self.pane_mut(s);
                if resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && pane.cursor_pos().is_none()
                    && !pane.is_empty()
                {
                    pane.cursor_to(0, false, false);
                }
                pane.set_filter(filter);
            }
        });
        if new_folder {
            self.active = s;
            self.run(Cmd::NewFolder);
        }
        if search {
            self.active = s;
            self.run(Cmd::Search);
        }
        ui.add_space(6.0);
    }

    fn address_bar(&mut self, ui: &mut Ui, s: usize, width: f32) {
        let height = 34.0;
        if let Some(text) = &mut self.sides[s].address {
            let resp = ui.add(
                TextEdit::singleline(text)
                    .id_salt(("address", s))
                    .desired_width(width),
            );
            if std::mem::take(&mut self.sides[s].focus_address) {
                resp.request_focus();
            }
            if resp.lost_focus() {
                let text = self.sides[s].address.take().unwrap_or_default();
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    match resolve_input(&text, self.current(s).as_deref()) {
                        Ok(p) => self.navigate(s, p),
                        Err(e) => self.notify(e),
                    }
                }
            }
            return;
        }
        let crumbs = self.current(s).map(|p| breadcrumbs(&p)).unwrap_or_default();
        let mut target = None;
        let mut new_tab = None;
        let (rect, bg) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
        ui.painter().rect_filled(rect, 6.0, SURFACE);
        ui.painter().rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.0, BORDER),
            egui::StrokeKind::Inside,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(4.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        child.set_clip_rect(rect);
        // Laid out right-to-left so the deepest folders stay visible when the path is long.
        for (i, (label, path)) in crumbs.iter().enumerate().rev() {
            let r = child
                .add(Button::new(label).frame(false))
                .on_hover_text(display_path(path));
            if r.middle_clicked() {
                new_tab = Some(path.clone());
            } else if r.clicked() {
                target = Some(path.clone());
            }
            if i > 0 {
                child.label(RichText::new("›").weak());
            }
        }
        let edit = bg.clicked();
        bg.on_hover_text(
            "Click to type a path (Ctrl+L). Middle-click a folder to open it in a new tab",
        );
        if let Some(t) = target {
            self.navigate(s, t);
        } else if let Some(t) = new_tab {
            self.open_tab(s, t, false);
        } else if edit {
            self.begin_address_edit(s);
        }
    }

    // ---- status -------------------------------------------------------------

    fn status_bar(&mut self, ui: &mut Ui, s: usize) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, CANVAS);
        let show_notice = !self.split || self.active == s;
        let tab = self.sides[s].tabs.active();
        let pane = &tab.pane;
        ui.horizontal(|ui| {
            let (n, total) = (pane.len(), pane.total());
            if pane.filter().is_empty() {
                ui.label(
                    RichText::new(if n == 1 {
                        "1 item".to_owned()
                    } else {
                        format!("{n} items")
                    })
                    .color(MUTED),
                );
                if total > n {
                    ui.label(
                        RichText::new(format!("({} hidden — Ctrl+H to show)", total - n)).weak(),
                    );
                }
            } else {
                ui.label(RichText::new(format!("{n} of {total} items match")).color(MUTED));
            }
            let (sel, bytes) = pane.selection_summary();
            if sel > 0 {
                ui.separator();
                ui.label(if bytes > 0 {
                    format!("{sel} selected, {}", format_size(bytes))
                } else {
                    format!("{sel} selected")
                });
            }
            match pane.state() {
                LoadState::Loading => {
                    ui.separator();
                    ui.spinner();
                    ui.label(format!("Loading… {total}"));
                }
                LoadState::Ready { elapsed, skipped } => {
                    ui.separator();
                    ui.label(RichText::new(format!("Listed in {} ms", elapsed.as_millis())).weak());
                    if *skipped > 0 {
                        ui.label(
                            RichText::new(format!("⚠ {skipped} items couldn't be read"))
                                .color(ui.visuals().warn_fg_color),
                        );
                    }
                    if tab.watch.unavailable {
                        ui.label(RichText::new("Auto-refresh unavailable here — press F5").weak());
                    }
                }
                _ => {}
            }
            if show_notice
                && let Some((text, at)) = &self.notice
                && at.elapsed() < NOTICE_TIME
            {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(text).color(ui.visuals().warn_fg_color));
                });
                ui.ctx().request_repaint_after(NOTICE_TIME);
            }
        });
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= NOTICE_TIME)
        {
            self.notice = None;
        }
    }

    // ---- content ------------------------------------------------------------

    fn content(&mut self, ui: &mut Ui, s: usize) {
        if let LoadState::Failed(err) = self.pane(s).state() {
            let err = err.clone();
            let can_back = self.pane(s).history().can_go_back();
            let mut action = None;
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label(RichText::new(err.summary()).size(20.0).strong());
                ui.label(RichText::new(display_path(&err.path)).monospace());
                ui.label(RichText::new(&err.detail).color(MUTED));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 260.0).max(0.0) / 2.0);
                    if ui.button("Retry").clicked() {
                        action = Some(0);
                    }
                    if ui.add_enabled(can_back, Button::new("Go back")).clicked() {
                        action = Some(1);
                    }
                    if err.kind == FsErrorKind::NotADirectory && ui.button("Open file").clicked() {
                        action = Some(2);
                    }
                });
            });
            match action {
                Some(0) => self.pane_mut(s).refresh(),
                Some(1) => self.pane_mut(s).back(1),
                Some(2) => self.open_files(vec![err.path.clone()]),
                _ => {}
            }
            return;
        }

        let pane = self.pane(s);
        let loading = matches!(pane.state(), LoadState::Loading);
        if pane.is_empty() {
            let filter = pane.filter().to_owned();
            let total = pane.total();
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.24).max(36.0));
                if loading {
                    ui.spinner();
                    ui.label(RichText::new("Loading folder…").color(MUTED));
                } else if !filter.is_empty() {
                    icons::draw(ui, Icon::Search, 32.0, MUTED);
                    ui.add_space(12.0);
                    ui.label(RichText::new("No matching items").size(18.0).strong());
                    ui.label(
                        RichText::new(format!("Nothing in this folder matches “{filter}”."))
                            .color(MUTED),
                    );
                } else if total > 0 {
                    icons::draw(ui, Icon::Folder, 32.0, MUTED);
                    ui.add_space(12.0);
                    ui.label(RichText::new("This folder is empty").size(18.0).strong());
                    ui.label(
                        RichText::new("Only hidden items are here. Press Ctrl+H to show them.")
                            .color(MUTED),
                    );
                } else {
                    icons::draw(ui, Icon::Folder, 32.0, MUTED);
                    ui.add_space(12.0);
                    ui.label(RichText::new("This folder is empty").size(18.0).strong());
                    ui.label(RichText::new("Create a folder or copy files here.").color(MUTED));
                }
            });
            return;
        }
        let id = self.sides[s].tabs.active().id;
        ui.push_id(("table", id), |ui| self.table(ui, s));
    }

    fn table(&mut self, ui: &mut Ui, s: usize) {
        let scroll_to = self.pane_mut(s).take_scroll_request();
        // A rename whose item is no longer listed here (navigated away, deleted) is dropped.
        if let Some(r) = &self.sides[s].rename
            && self.pane(s).find(&r.path).is_none()
            && !matches!(self.pane(s).state(), LoadState::Loading)
        {
            self.sides[s].rename = None;
        }
        let side = &mut self.sides[s];
        let pane = &side.tabs.active().pane;
        let rename = &mut side.rename;
        let mut rename_result = None;
        let sort = pane.sort();
        let mut new_sort = None;
        let mut action = None;
        let mut menu = None;
        let mut non_ascii = String::new();

        let available_width = ui.available_width();
        let show_date = available_width >= 360.0;
        let show_type = available_width >= 500.0;
        let date_width = if available_width < 520.0 {
            105.0
        } else {
            130.0
        };
        let type_width = if available_width < 620.0 { 80.0 } else { 110.0 };
        let size_min = if available_width < 360.0 { 54.0 } else { 64.0 };
        let fixed_width = size_min
            + if show_date { date_width } else { 0.0 }
            + if show_type { type_width } else { 0.0 }
            + 20.0;
        let name_width = (available_width - fixed_width).clamp(96.0, 420.0);
        let mut tb = TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .auto_shrink(false)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(name_width)
                    .at_least(96.0)
                    .clip(true)
                    .resizable(true),
            );
        if show_date {
            tb = tb.column(
                Column::initial(date_width)
                    .at_least(72.0)
                    .clip(true)
                    .resizable(true),
            );
        }
        if show_type {
            tb = tb.column(
                Column::initial(type_width)
                    .at_least(58.0)
                    .clip(true)
                    .resizable(true),
            );
        }
        tb = tb.column(Column::remainder().at_least(size_min));
        if let Some(p) = scroll_to {
            tb = tb.scroll_to_row(p, None);
        }
        let mut columns = vec![("Name", SortKey::Name)];
        if show_date {
            columns.push(("Date modified", SortKey::Modified));
        }
        if show_type {
            columns.push(("Type", SortKey::Type));
        }
        columns.push(("Size", SortKey::Size));
        tb.header(34.0, |mut h| {
            for (label, key) in columns {
                h.col(|ui| {
                    let arrow = match (sort.key == key, sort.ascending) {
                        (true, true) => " ▲",
                        (true, false) => " ▼",
                        _ => "",
                    };
                    if ui
                        .add(
                            Button::new(
                                RichText::new(format!("{label}{arrow}"))
                                    .strong()
                                    .color(MUTED),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        new_sort = Some(sort.toggled(key));
                    }
                });
            }
        })
        .body(|body| {
            body.rows(ROW_HEIGHT, pane.len(), |mut row| {
                let pos = row.index();
                let e = pane.entry(pos);
                if !e.display_name.is_ascii() {
                    non_ascii.push_str(&e.display_name);
                }
                row.set_selected(pane.is_selected(pos));
                let weak = e.hidden || e.system;
                let style = |t: String| {
                    if weak {
                        RichText::new(t).weak()
                    } else {
                        RichText::new(t)
                    }
                };
                row.col(|ui| {
                    if let Some(r) = rename.as_mut().filter(|r| r.path == e.path) {
                        rename_result =
                            crate::ops_ui::rename_field(ui, r, egui::Id::unique(("rename", s)));
                        return;
                    }
                    let icon = if e.is_dir { Icon::Folder } else { Icon::File };
                    let link = if e.is_link { " ↗" } else { "" };
                    ui.horizontal(|ui| {
                        icons::draw(ui, icon, 18.0, if e.is_dir { ACCENT } else { MUTED });
                        ui.add(Label::new(style(format!("{}{link}", e.display_name))).truncate())
                            .on_hover_text(&e.display_name);
                    });
                });
                if show_date {
                    row.col(|ui| {
                        ui.label(style(e.modified.map(format_time).unwrap_or_default()));
                    });
                }
                if show_type {
                    row.col(|ui| {
                        ui.add(Label::new(style(e.type_label())).truncate());
                    });
                }
                row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(style(e.size.map(format_size).unwrap_or_default()));
                    });
                });
                let r = row.response();
                if r.double_clicked() {
                    action = Some(RowAction::Activate(pos));
                } else if r.middle_clicked() && e.is_dir {
                    action = Some(RowAction::NewTab(pos));
                } else if r.clicked() {
                    let m = r.ctx.input(|i| i.modifiers);
                    action = Some(RowAction::Click {
                        pos,
                        ctrl: m.command,
                        shift: m.shift,
                    });
                } else if r.secondary_clicked() {
                    action = Some(RowAction::Secondary(pos));
                }
                r.context_menu(|ui| {
                    let ctx = ui.ctx().clone();
                    let item = |ui: &mut Ui, label: &str, cmd: Option<Cmd>| {
                        let sc = cmd.map(|c| shortcut_text(&ctx, c)).unwrap_or_default();
                        ui.add(Button::new(label).shortcut_text(sc)).clicked()
                    };
                    if item(ui, "Open", None) {
                        menu = Some(None);
                    }
                    if e.is_dir {
                        if item(ui, "Open in new tab", Some(Cmd::OpenInNewTab)) {
                            menu = Some(Some(Cmd::OpenInNewTab));
                        }
                        if item(ui, "Open in other pane", None) {
                            menu = Some(Some(Cmd::ShowInOtherSide));
                        }
                    } else {
                        if item(ui, "Open with...", Some(Cmd::OpenWith)) {
                            menu = Some(Some(Cmd::OpenWith));
                        }
                        if crate::archive::is_supported(&e.path)
                            && item(ui, "Browse ZIP archive", Some(Cmd::BrowseArchive))
                        {
                            menu = Some(Some(Cmd::BrowseArchive));
                        }
                    }
                    ui.separator();
                    for (label, cmd) in [
                        ("Cut", Cmd::CutItems),
                        ("Copy", Cmd::CopyItems),
                        ("Paste", Cmd::Paste),
                        ("Duplicate", Cmd::Duplicate),
                        ("Rename", Cmd::Rename),
                        ("Delete", Cmd::Trash),
                        ("Delete permanently", Cmd::DeletePermanently),
                    ] {
                        if item(ui, label, Some(cmd)) {
                            menu = Some(Some(cmd));
                        }
                    }
                    ui.separator();
                    if item(ui, "Copy to other pane", None) {
                        menu = Some(Some(Cmd::CopyToOther));
                    }
                    if item(ui, "Move to other pane", None) {
                        menu = Some(Some(Cmd::MoveToOther));
                    }
                    ui.separator();
                    if item(ui, "Copy path", Some(Cmd::CopyPath)) {
                        menu = Some(Some(Cmd::CopyPath));
                    }
                    if item(ui, "Copy name", None) {
                        menu = Some(Some(Cmd::CopyName));
                    }
                    if item(ui, "Show in Windows Explorer", None) {
                        menu = Some(Some(Cmd::Reveal));
                    }
                    if e.is_dir {
                        ui.separator();
                        if item(ui, "Pin to Favorites", None) {
                            menu = Some(Some(Cmd::ToggleFavorite));
                        }
                    } else if crate::win::is_mountable_image(&e.path) {
                        ui.separator();
                        if item(ui, "Mount image", Some(Cmd::MountImage)) {
                            menu = Some(Some(Cmd::MountImage));
                        }
                    }
                });
            });
        });

        match rename_result {
            Some(crate::ops_ui::RenameResult::Commit) => {
                self.commit_rename(s);
            }
            Some(crate::ops_ui::RenameResult::Cancel) => self.sides[s].rename = None,
            None => {}
        }
        if !non_ascii.is_empty() {
            self.fonts.ensure(&self.ctx, &non_ascii);
        }
        if let Some(sort) = new_sort {
            self.pane_mut(s).set_sort(sort);
        }
        match action {
            Some(RowAction::Click { pos, ctrl, shift }) => self.pane_mut(s).click(pos, ctrl, shift),
            Some(RowAction::Activate(pos)) => {
                self.pane_mut(s).click(pos, false, false);
                self.activate(s);
            }
            Some(RowAction::Secondary(pos)) => self.pane_mut(s).ensure_selected(pos),
            Some(RowAction::NewTab(pos)) => {
                let p = self.pane(s).entry(pos).path.clone();
                self.open_tab(s, p, false);
            }
            None => {}
        }
        if let Some(cmd) = menu {
            self.active = s;
            self.menu_command(s, cmd);
        }
    }

    /// Context-menu commands act on the right-clicked selection rather than the current folder.
    fn menu_command(&mut self, s: usize, cmd: Option<Cmd>) {
        let first_dir = self
            .pane(s)
            .selected_entries()
            .find(|e| e.is_dir)
            .map(|e| e.path.clone());
        match cmd {
            None => self.activate(s),
            Some(Cmd::ShowInOtherSide) => {
                if let Some(p) = first_dir {
                    self.split = true;
                    self.navigate(1 - s, p);
                }
            }
            Some(Cmd::ToggleFavorite) => {
                if let Some(p) = first_dir
                    && !self.is_favorite(Some(&p))
                {
                    self.favorites.push(p);
                }
            }
            Some(c) => self.run(c),
        }
    }
}

pub(crate) fn format_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}
