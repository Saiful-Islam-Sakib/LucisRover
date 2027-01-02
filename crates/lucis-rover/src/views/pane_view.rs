//! Rendering of one side (pane) in the approved design: command strip, folder title, the file
//! list (see `filelist.rs`), optional details pane, and the status bar.

use eframe::egui::{
    self, Align, Button, FontId, Layout, Popup, PopupCloseBehavior, Pos2, Rect, RichText, Sense,
    Stroke, Ui, UiBuilder, Vec2,
};
use lucis_rover_core::{
    error::FsErrorKind, format::format_size, pane::LoadState, path::display_path,
};

use crate::{
    app::{App, NOTICE_TIME},
    commands::{Cmd, Source, info, shortcut_text},
    filelist::{group_menu, sort_menu, view_menu},
    fonts,
    services::snippets::Snippet,
    settings::ViewMode,
    theme::{self, Theme, glyph},
    ui::widgets::{command_button_width, group_break_width},
    views::strip_fit::Fit,
};

const COMMANDS_H: f32 = 49.0;
const TITLE_H: f32 = 54.0;
const STATUS_H: f32 = 32.0;
pub(crate) const DETAILS_W: f32 = 256.0;

/// The edit commands: on the strip, or in the More menu when the pane is too narrow.
const EDIT_COMMANDS: [(char, &str, Cmd); 5] = [
    (glyph::CUT, "Cut", Cmd::CutItems),
    (glyph::COPY, "Copy", Cmd::CopyItems),
    (glyph::PASTE, "Paste", Cmd::Paste),
    (glyph::RENAME, "Rename", Cmd::Rename),
    (glyph::DELETE, "Delete", Cmd::Trash),
];

/// Picks the [`Fit`] step for a strip as wide as `ui`, from the same widths the buttons use.
fn strip_fit(ui: &Ui, plugins: usize) -> Fit {
    const GAP: f32 = 3.0;
    // Room kept between the left and right parts, so they never touch.
    const SEPARATION: f32 = 16.0;
    let icon = 32.0 + GAP;
    let group = group_break_width(ui) + GAP;
    let pads = if Theme::get(ui.ctx()).liquid.is_some() {
        2.0 * 3.0
    } else {
        0.0
    };
    let command = |label: &str, chevron: bool| command_button_width(ui, true, label, chevron) + GAP;
    let needed = |fit: Fit| {
        let primary = |l: &'static str| if fit.primary_labels() { l } else { "" };
        let secondary = |l: &'static str| if fit.secondary_labels() { l } else { "" };
        // With nothing on the left there is no left pill either.
        let mut left = if fit.new_inline() {
            pads + command(primary("New folder"), false)
        } else {
            0.0
        };
        if fit.edit_inline() {
            left += group + EDIT_COMMANDS.len() as f32 * icon;
        }
        if fit.tools_inline() {
            left += group + command(secondary("Terminal"), false);
            if plugins > 0 {
                left += group + plugins as f32 * icon;
            }
        }
        let mut right =
            pads + icon + command(primary("View"), true) + command(primary("Sort"), true);
        if fit.details_button() {
            right += command(secondary("Details"), false);
        }
        left + SEPARATION + right
    };
    Fit::choose(ui.max_rect().width(), needed)
}

enum StripAction {
    Cmd(Cmd),
    Sort(lucis_rover_core::sort::SortSpec),
    Group(lucis_rover_core::group::GroupBy),
    View(ViewMode),
    Plugin(crate::plugins_ui::ActionRef),
}

impl App {
    pub(crate) fn side(&mut self, ui: &mut Ui, s: usize) {
        let t = Theme::get(ui.ctx());
        let full = ui.max_rect();
        self.navigation.sides[s].rect = full;
        let painter = ui.painter();
        if t.surface_bg.is_opaque() {
            painter.rect_filled(full, 0, t.surface);
        }
        if self.navigation.sides[s].tabs.active().archive.is_some() {
            self.archive_tab_view(ui, s);
            ui.allocate_rect(full, Sense::hover());
            return;
        }

        let commands = Rect::from_min_size(full.min, Vec2::new(full.width(), COMMANDS_H));
        let status =
            Rect::from_x_y_ranges(full.x_range(), full.bottom() - STATUS_H..=full.bottom());
        let mut main = Rect::from_x_y_ranges(full.x_range(), commands.bottom()..=status.top());
        if t.liquid.is_none() {
            painter.hline(
                commands.x_range(),
                commands.bottom() - 0.5,
                Stroke::new(1.0, t.line),
            );
            painter.hline(
                status.x_range(),
                status.top() + 0.5,
                Stroke::new(1.0, t.line),
            );
        }
        if self.navigation.split && self.navigation.active == s {
            painter.hline(full.x_range(), full.top() + 1.0, Stroke::new(2.0, t.accent));
        }

        let details = self.preferences.settings.details_pane && main.width() > DETAILS_W + 300.0;
        if details {
            let pane_rect =
                Rect::from_x_y_ranges(main.right() - DETAILS_W..=main.right(), main.y_range());
            main.max.x = pane_rect.left();
            ui.painter().vline(
                pane_rect.left() + 0.5,
                pane_rect.y_range(),
                Stroke::new(1.0, t.line),
            );
            let mut c = ui.new_child(
                UiBuilder::new()
                    .max_rect(pane_rect)
                    .id_salt(("details-pane", s)),
            );
            c.set_clip_rect(pane_rect.intersect(ui.clip_rect()));
            self.details_pane(&mut c, s);
        }

        let mut c = ui.new_child(
            UiBuilder::new()
                .max_rect(commands.shrink2(Vec2::new(17.0, 0.0)))
                .id_salt(("commands", s)),
        );
        c.set_clip_rect(commands.intersect(ui.clip_rect()));
        self.command_strip(&mut c, s, &t);

        let title = Rect::from_min_size(main.min, Vec2::new(main.width(), TITLE_H));
        self.title_row(ui, s, title, &t);

        let list = Rect::from_x_y_ranges(main.x_range(), title.bottom()..=main.bottom());
        let mut c = ui.new_child(UiBuilder::new().max_rect(list).id_salt(("content", s)));
        c.set_clip_rect(list.intersect(ui.clip_rect()));
        self.content(&mut c, s, &t);

        let mut c = ui.new_child(
            UiBuilder::new()
                .max_rect(status.shrink2(Vec2::new(22.0, 0.0)))
                .id_salt(("status", s))
                .layout(Layout::left_to_right(Align::Center)),
        );
        c.set_clip_rect(status.intersect(ui.clip_rect()));
        self.status_bar(&mut c, s, &t);
        ui.allocate_rect(full, Sense::hover());
    }

    // ---- command strip ----------------------------------------------------------------

    fn command_strip(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let has_dir = self.current(s).is_some();
        let has_sel = self.pane(s).selection_summary().0 > 0;
        let source = Source::Toolbar {
            directory: has_dir,
            selection: has_sel,
        };
        let ctx = ui.ctx().clone();
        let tip = |label: &str, cmd: Cmd| {
            let sc = shortcut_text(&ctx, cmd);
            if sc.is_empty() {
                label.to_owned()
            } else {
                format!("{label} ({sc})")
            }
        };
        let mut action = None;
        let sort = self.pane(s).sort();
        let group = self.pane(s).group_by();
        let view = self.navigation.sides[s].tabs.active().view;
        let plugin_buttons = crate::plugins_ui::menu_items(
            &self.features.plugins.active,
            lucis_rover_plugins::Place::Toolbar,
            None,
        );
        const PILL_H: f32 = 37.0;
        const GAP: f32 = 3.0;
        let fit = strip_fit(ui, plugin_buttons.len());
        let mut layout = Layout::left_to_right(Align::Center);
        layout.main_wrap = false;
        ui.with_layout(layout, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let label = |l: &'static str| if fit.primary_labels() { l } else { "" };
            let label2 = |l: &'static str| if fit.secondary_labels() { l } else { "" };
            // Every left-side item needs `new_inline`; without it the left pill is left out.
            if fit.new_inline() {
                let mut slot = theme::GlassSlot::begin(ui);
                if theme::command_button(
                    ui,
                    Some(glyph::NEW_FOLDER),
                    label("New folder"),
                    false,
                    false,
                    info(Cmd::NewFolder).enabled(source),
                )
                .on_hover_text(tip("New folder", Cmd::NewFolder))
                .clicked()
                {
                    action = Some(StripAction::Cmd(Cmd::NewFolder));
                }
                if fit.edit_inline() {
                    theme::group_break(ui, &mut slot, PILL_H);
                    for (g, name, cmd) in EDIT_COMMANDS {
                        if theme::icon_button(ui, g, info(cmd).enabled(source))
                            .on_hover_text(tip(name, cmd))
                            .clicked()
                        {
                            action = Some(StripAction::Cmd(cmd));
                        }
                    }
                }
                if fit.tools_inline() {
                    theme::group_break(ui, &mut slot, PILL_H);
                    if theme::command_button(
                        ui,
                        Some(glyph::TERMINAL),
                        label2("Terminal"),
                        false,
                        false,
                        info(Cmd::Terminal).enabled(source),
                    )
                    .on_hover_text(tip("Open terminal here", Cmd::Terminal))
                    .clicked()
                    {
                        action = Some(StripAction::Cmd(Cmd::Terminal));
                    }
                }
                if !plugin_buttons.is_empty() && fit.tools_inline() {
                    theme::group_break(ui, &mut slot, PILL_H);
                    for b in &plugin_buttons {
                        let sc = b.shortcut.map(|k| ctx.format_shortcut(&k));
                        let hover = match sc {
                            Some(sc) => format!("{} ({sc}) - {} plugin", b.title, b.plugin_name),
                            None => format!("{} - {} plugin", b.title, b.plugin_name),
                        };
                        if theme::icon_button(ui, b.icon, has_dir)
                            .on_hover_text(hover)
                            .clicked()
                        {
                            action = Some(StripAction::Plugin(b.r.clone()));
                        }
                    }
                }
                slot.end_pill(ui, PILL_H, 1.1);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let slot = theme::GlassSlot::begin(ui);
                let more = theme::icon_button(ui, glyph::MORE, true).on_hover_text("More");
                Popup::menu(&more).show(|ui| {
                    ui.set_min_width(230.0);
                    // Commands the strip folded away for lack of width.
                    if !fit.new_inline() {
                        let button = crate::ui::widgets::icon_text(
                            crate::theme::glyph::NEW_FOLDER,
                            "New folder",
                        )
                        .shortcut_text(shortcut_text(ui.ctx(), Cmd::NewFolder));
                        if ui
                            .add_enabled(info(Cmd::NewFolder).enabled(source), button)
                            .clicked()
                        {
                            action = Some(StripAction::Cmd(Cmd::NewFolder));
                        }
                    }
                    if !fit.edit_inline() {
                        for (_, l, cmd) in EDIT_COMMANDS {
                            let button = Button::new(crate::theme::mi(l))
                                .shortcut_text(shortcut_text(ui.ctx(), cmd));
                            if ui.add_enabled(info(cmd).enabled(source), button).clicked() {
                                action = Some(StripAction::Cmd(cmd));
                            }
                        }
                    }
                    if !fit.tools_inline() {
                        let button = crate::ui::widgets::icon_text(
                            crate::theme::glyph::TERMINAL,
                            "Open terminal here",
                        )
                        .shortcut_text(shortcut_text(ui.ctx(), Cmd::Terminal));
                        if ui
                            .add_enabled(info(Cmd::Terminal).enabled(source), button)
                            .clicked()
                        {
                            action = Some(StripAction::Cmd(Cmd::Terminal));
                        }
                        for b in &plugin_buttons {
                            if ui
                                .add_enabled(has_dir, Button::new(&b.title))
                                .on_hover_text(format!("{} plugin", b.plugin_name))
                                .clicked()
                            {
                                action = Some(StripAction::Plugin(b.r.clone()));
                            }
                        }
                    }
                    if !fit.edit_inline() || !fit.tools_inline() {
                        ui.separator();
                    }
                    for (l, cmd) in [
                        ("Select all", Cmd::SelectAll),
                        ("Copy path", Cmd::CopyPath),
                        ("Undo", Cmd::Undo),
                        ("Redo", Cmd::Redo),
                    ] {
                        if ui
                            .add(
                                Button::new(crate::theme::mi(l))
                                    .shortcut_text(shortcut_text(ui.ctx(), cmd)),
                            )
                            .clicked()
                        {
                            action = Some(StripAction::Cmd(cmd));
                        }
                    }
                    ui.separator();
                    for (l, cmd) in [
                        ("Search subfolders", Cmd::Filter),
                        ("Go to folder…", Cmd::GoTo),
                        ("Command palette", Cmd::CommandPalette),
                        ("Storage and drives", Cmd::OpenStorage),
                        ("Find duplicate files…", Cmd::FindDuplicates),
                        ("Disk usage…", Cmd::DiskUsage),
                        ("Compare folders…", Cmd::CompareFolders),
                        ("Compare split panes", Cmd::ComparePanes),
                        ("Open as administrator", Cmd::RunAsAdmin),
                    ] {
                        if ui
                            .add(
                                Button::new(crate::theme::mi(l))
                                    .shortcut_text(shortcut_text(ui.ctx(), cmd)),
                            )
                            .clicked()
                        {
                            action = Some(StripAction::Cmd(cmd));
                        }
                    }
                    ui.separator();
                    if ui
                        .add(
                            crate::ui::widgets::icon_text(
                                crate::theme::glyph::SETTINGS,
                                "Settings",
                            )
                            .shortcut_text(shortcut_text(ui.ctx(), Cmd::OpenSettings)),
                        )
                        .clicked()
                    {
                        action = Some(StripAction::Cmd(Cmd::OpenSettings));
                    }
                });
                let details_on = self.preferences.settings.details_pane;
                if fit.details_button()
                    && theme::command_button(
                        ui,
                        Some(glyph::PANE),
                        label2("Details"),
                        false,
                        details_on,
                        true,
                    )
                    .on_hover_text(tip("Details pane", Cmd::ToggleDetailsPane))
                    .clicked()
                {
                    action = Some(StripAction::Cmd(Cmd::ToggleDetailsPane));
                }
                let view_glyph = match view {
                    ViewMode::Details => glyph::LIST,
                    ViewMode::Columns => glyph::COLUMNS,
                    _ => glyph::GRID,
                };
                let vb =
                    theme::command_button(ui, Some(view_glyph), label("View"), true, false, true)
                        .on_hover_text("View options");
                let mut view_out = None;
                let mut toggles = Vec::new();
                Popup::menu(&vb)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(220.0);
                        view_menu(ui, view, &mut view_out);
                        ui.separator();
                        let st = &self.preferences.settings;
                        for (label, on, cmd) in [
                            ("Hidden items", st.show_hidden, Some(Cmd::ToggleHidden)),
                            ("File name extensions", !st.hide_extensions, None),
                            ("Item check boxes", st.checkboxes, None),
                            (
                                "Details pane",
                                st.details_pane,
                                Some(Cmd::ToggleDetailsPane),
                            ),
                            ("Dual pane", self.navigation.split, Some(Cmd::ToggleSplit)),
                        ] {
                            let mut v = on;
                            if ui.checkbox(&mut v, label).clicked() {
                                toggles.push((label, cmd));
                            }
                        }
                    });
                if let Some(v) = view_out {
                    action = Some(StripAction::View(v));
                }
                for (label, cmd) in toggles {
                    match (label, cmd) {
                        (_, Some(c)) => action = Some(StripAction::Cmd(c)),
                        ("File name extensions", None) => {
                            self.preferences.settings.hide_extensions =
                                !self.preferences.settings.hide_extensions
                        }
                        _ => {
                            self.preferences.settings.checkboxes =
                                !self.preferences.settings.checkboxes
                        }
                    }
                }
                let sb =
                    theme::command_button(ui, Some(glyph::SORT), label("Sort"), true, false, true)
                        .on_hover_text("Sort and group");
                let mut sort_out = None;
                let mut group_out = None;
                Popup::menu(&sb)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(200.0);
                        sort_menu(ui, sort, &mut sort_out);
                        ui.separator();
                        ui.label(RichText::new("Group by").size(t.small()).color(t.muted));
                        group_menu(ui, group, &mut group_out);
                    });
                if let Some(v) = sort_out {
                    action = Some(StripAction::Sort(v));
                }
                if let Some(g) = group_out {
                    action = Some(StripAction::Group(g));
                }
                slot.end_pill(ui, PILL_H, 1.1);
            });
        });
        let Some(action) = action else { return };
        self.navigation.active = s;
        match action {
            StripAction::Cmd(c) => self.run(c),
            StripAction::Sort(v) => self.set_sort(s, v),
            StripAction::Group(g) => self.set_group(s, g),
            StripAction::View(v) => self.set_view(s, v),
            StripAction::Plugin(r) => {
                self.navigation.active = s;
                self.run_plugin(&r, lucis_rover_plugins::Place::Toolbar);
            }
        }
    }

    // ---- title ----------------------------------------------------------------------

    fn title_row(&self, ui: &mut Ui, s: usize, rect: Rect, t: &Theme) {
        let tab = self.navigation.sides[s].tabs.active();
        let pane = &tab.pane;
        let dim = self.navigation.split && self.navigation.active != s;
        let base = rect.top() + 20.0;
        let tagged = pane.is_results() && crate::tags::is_tag_query(&tab.search.text);
        let heading = if let Some(label) = &tab.search.label {
            label.clone()
        } else if tagged {
            "Tagged items".to_owned()
        } else if pane.is_results() {
            format!("Results in {}", tab.title())
        } else {
            tab.title()
        };
        let title = theme::galley(
            ui,
            &heading,
            FontId::new(20.0, fonts::semibold()),
            if dim { t.muted } else { t.text },
            (rect.width() - 50.0 - 200.0).max(80.0),
        );
        let x = rect.left() + 25.0;
        let tw = title.size().x;
        let th = title.size().y;
        ui.painter().galley(Pos2::new(x, base), title, t.text);
        let page_at = pane
            .current()
            .filter(|p| lucis_rover_core::path::is_page(p));
        let page = page_at.is_some();
        let (n, unit) = match page_at {
            Some(p) => self.page_count(p),
            None if pane.is_results() => (pane.len(), "match"),
            None => (pane.len(), "item"),
        };
        let count = if n == 1 {
            format!("1 {unit}")
        } else if unit == "match" {
            format!("{n} matches")
        } else {
            format!("{n} {unit}s")
        };
        let small = theme::galley(
            ui,
            &count,
            FontId::proportional(t.small() + 1.0),
            t.muted,
            160.0,
        );
        let sy = base + th - small.size().y - 3.0;
        ui.painter()
            .galley(Pos2::new(x + tw + 10.0, sy), small, t.muted);
        if rect.width() > 560.0 && !page {
            let hint = if tagged {
                "On every drive — Esc in the search box returns".to_owned()
            } else if pane.is_results() && tab.search.files.is_some() {
                "This folder and all subfolders — Esc returns to the folder".to_owned()
            } else if pane.is_results() {
                "This folder and all subfolders — Esc in the search box returns".to_owned()
            } else if !pane.filter().is_empty() {
                format!("Filtered by \"{}\" — Esc clears", pane.filter())
            } else if pane.group_by() != lucis_rover_core::group::GroupBy::None {
                "Click a group heading to select it".to_owned()
            } else {
                "Type to jump to a name".to_owned()
            };
            let g = theme::galley(ui, &hint, FontId::proportional(t.small()), t.faint, 380.0);
            let hx = rect.right() - 25.0 - g.size().x;
            ui.painter().galley(Pos2::new(hx, sy + 1.0), g, t.faint);
        }
    }

    // ---- status -----------------------------------------------------------------------

    fn status_bar(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let show_notice =
            (!self.navigation.split || self.navigation.active == s) && self.draws_notice();
        let tab = self.navigation.sides[s].tabs.active();
        let pane = &tab.pane;
        let text = |s: String| RichText::new(s).size(t.small()).color(t.muted);
        let dot = |ui: &mut Ui| {
            ui.label(RichText::new("·").size(t.small()).color(t.faint));
        };
        ui.spacing_mut().item_spacing.x = 10.0;
        if let Some(p) = pane
            .current()
            .filter(|p| lucis_rover_core::path::is_page(p))
        {
            let (n, unit) = self.page_count(p);
            ui.label(text(if n == 1 {
                format!("1 {unit}")
            } else {
                format!("{n} {unit}s")
            }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if show_notice
                    && let Some((note, at)) = &self.presentation.notice
                    && at.elapsed() < NOTICE_TIME
                {
                    notice_label(ui, note, t);
                    ui.ctx().request_repaint_after(NOTICE_TIME);
                }
            });
            if self
                .presentation
                .notice
                .as_ref()
                .is_some_and(|(_, at)| at.elapsed() >= NOTICE_TIME)
            {
                self.presentation.notice = None;
            }
            return;
        }
        let (n, total) = (pane.len(), pane.total());
        let search = &tab.search;
        if pane.is_results() || search.status.as_ref().is_some_and(|s| s.error.is_some()) {
            let st = search.status.as_ref();
            if let Some(e) = st.and_then(|s| s.error.as_deref()) {
                notice_label(ui, e, t);
            } else {
                let found = st.map_or(n, |s| s.total);
                ui.label(text(match found {
                    1 => "1 result".to_owned(),
                    _ => format!("{} results", crate::boxsearch::thousands(found)),
                }));
                if let Some(st) = st.filter(|s| s.total > s.count) {
                    dot(ui);
                    ui.label(text(format!(
                        "showing the first {} — refine the search",
                        crate::boxsearch::thousands(st.count)
                    )));
                }
            }
            let (sel, bytes) = pane.selection_summary();
            if sel > 0 {
                dot(ui);
                ui.label(text(if bytes > 0 {
                    format!("{sel} selected, {}", format_size(bytes))
                } else {
                    format!("{sel} selected")
                }));
            }
            if let Some(note) = st.and_then(|status| status.note.as_deref()) {
                dot(ui);
                ui.label(
                    RichText::new("Search source warning")
                        .size(t.small())
                        .color(t.warn),
                )
                .on_hover_text(note);
            }
            let mut save = false;
            if search.label.is_none()
                && st.is_some_and(|s| s.error.is_none())
                && !search.text.trim().is_empty()
            {
                dot(ui);
                save = ui
                    .link(RichText::new("Save search").size(t.small()))
                    .on_hover_text("Keep this search in the sidebar; it opens like a folder with the latest results")
                    .clicked();
            }
            if !search.content_terms.is_empty()
                && let Some(e) = pane.cursor_entry().filter(|e| !e.is_dir)
                && let Some(snippet) = self
                    .services
                    .snippets
                    .request(&e.path, &search.content_terms)
            {
                match snippet {
                    Snippet::Line(line) => {
                        dot(ui);
                        let w = (ui.available_width() - 160.0).max(60.0);
                        let g = theme::galley(ui, line, FontId::proportional(t.small()), t.text, w);
                        ui.label(g).on_hover_text(line);
                    }
                    Snippet::Error(error) => {
                        dot(ui);
                        ui.label(
                            RichText::new("Snippet unavailable")
                                .size(t.small())
                                .color(t.warn),
                        )
                        .on_hover_text(error);
                    }
                    Snippet::NoMatch => {}
                }
            }
            // While a search runs, the last result stays, dimmed, and "Searching…" fades in to
            // its left, so nothing jumps.
            let searching = crate::ui::widgets::busy_fade(
                ui,
                ui.scope_id().with("search-busy"),
                search.busy_after(),
            );
            let st = st.filter(|s| s.error.is_none());
            if st.is_some() || searching > 0.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(st) = st {
                        let how = if st.indexed {
                            "from the index"
                        } else {
                            "by scanning"
                        };
                        ui.scope(|ui| {
                            ui.multiply_opacity(1.0 - 0.5 * searching);
                            ui.label(
                                RichText::new(format!(
                                    "Found in {} ms {how}",
                                    st.elapsed.as_millis()
                                ))
                                .size(t.small())
                                .color(t.faint),
                            );
                        });
                    }
                    if searching > 0.0 {
                        ui.scope(|ui| {
                            ui.multiply_opacity(searching);
                            ui.label(text("Searching…".to_owned()));
                            crate::ui::widgets::busy_ring(ui, 12.0);
                        });
                    }
                });
            }
            if save {
                self.save_search_dialog(s);
            }
            return;
        }
        if pane.filter().is_empty() {
            ui.label(text(if n == 1 {
                "1 item".to_owned()
            } else {
                format!("{n} items")
            }));
            if total > n {
                dot(ui);
                ui.label(text(format!("{} hidden — Ctrl+H shows them", total - n)));
            }
        } else {
            ui.label(text(format!("{n} of {total} match")));
        }
        let (sel, bytes) = pane.selection_summary();
        if sel > 0 {
            dot(ui);
            ui.label(
                RichText::new(if bytes > 0 {
                    format!("{sel} selected, {}", format_size(bytes))
                } else {
                    format!("{sel} selected")
                })
                .size(t.small())
                .color(t.text),
            );
        }
        if self.preferences.settings.git_status
            && crate::tools::ready(&self.services.components.state, crate::tools::Comp::Git)
            && let Some(g) = pane.current().and_then(|p| self.services.git.view(p))
        {
            let r = g.repo;
            dot(ui);
            let mut s = format!("Git: {}", r.branch);
            if r.ahead > 0 {
                s.push_str(&format!(" ↑{}", r.ahead));
            }
            if r.behind > 0 {
                s.push_str(&format!(" ↓{}", r.behind));
            }
            s.push_str(&match r.changes {
                0 => " — clean".to_owned(),
                1 => " — 1 change".to_owned(),
                n => format!(" — {n} changes"),
            });
            ui.label(text(s)).on_hover_text(
                "M modified · A added · R renamed · U untracked · ! conflict · dimmed = ignored",
            );
        } else if self.preferences.settings.git_status
            && crate::tools::ready(&self.services.components.state, crate::tools::Comp::Git)
            && let Some(error) = pane.current().and_then(|p| self.services.git.error(p))
        {
            dot(ui);
            ui.label(text("Git unavailable".to_owned()))
                .on_hover_text(error);
        }
        match pane.state() {
            LoadState::Loading => {
                dot(ui);
                crate::ui::widgets::busy_ring(ui, 12.0);
                ui.label(text(format!("Loading… {total}")));
            }
            LoadState::Ready { elapsed, skipped } => {
                if *skipped > 0 {
                    dot(ui);
                    ui.label(
                        RichText::new(format!("{skipped} items couldn't be read"))
                            .size(t.small())
                            .color(t.warn),
                    );
                }
                if tab.watch.unavailable {
                    dot(ui);
                    ui.label(text("Auto-refresh unavailable here — press F5".to_owned()));
                }
                let ms = elapsed.as_millis();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if show_notice
                        && let Some((note, at)) = &self.presentation.notice
                        && at.elapsed() < NOTICE_TIME
                    {
                        notice_label(ui, note, t);
                        ui.ctx().request_repaint_after(NOTICE_TIME);
                    } else {
                        ui.label(
                            RichText::new(format!("Listed in {ms} ms"))
                                .size(t.small())
                                .color(t.faint),
                        );
                    }
                });
            }
            _ => {}
        }
        if self
            .presentation
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= NOTICE_TIME)
        {
            self.presentation.notice = None;
        }
    }

    // ---- content ----------------------------------------------------------------------

    fn content(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        if let Some(p) = self
            .pane(s)
            .current()
            .filter(|p| lucis_rover_core::path::is_page(p))
            .map(std::path::Path::to_path_buf)
        {
            if lucis_rover_core::path::is_network(&p) {
                self.network_page(ui, s, t);
            } else if lucis_rover_core::path::is_recycle_bin(&p) {
                self.recycle_bin_page(ui, s, t);
            } else if let Some(server) = lucis_rover_core::path::server_of(&p) {
                self.server_page(ui, s, t, server);
            } else {
                self.this_pc_page(ui, s, t);
            }
            return;
        }
        if let LoadState::Failed(err) = self.pane(s).state() {
            let err = err.clone();
            let can_back = self.pane(s).history().can_go_back();
            let needs_sign_in = crate::network::connection_root(&err.path).is_some()
                && matches!(
                    err.kind,
                    FsErrorKind::SignInRequired | FsErrorKind::PermissionDenied
                );
            let mut action = None;
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.18);
                ui.label(
                    RichText::new(glyph::WARNING.to_string())
                        .font(theme::icon_font(36.0))
                        .color(t.warn),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(err.summary())
                        .font(FontId::new(17.0, fonts::semibold()))
                        .color(t.text),
                );
                ui.label(RichText::new(display_path(&err.path)).color(t.muted));
                ui.scope(|ui| {
                    ui.set_max_width(ui.available_width().min(520.0));
                    crate::ui::widgets::message_bar(
                        ui,
                        crate::ui::widgets::Severity::Info,
                        &err.detail,
                    );
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 260.0).max(0.0) / 2.0);
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::REFRESH,
                            "Retry",
                        ))
                        .clicked()
                    {
                        action = Some(0);
                    }
                    if ui
                        .add_enabled(
                            can_back,
                            crate::ui::widgets::icon_text(crate::theme::glyph::BACK, "Go back"),
                        )
                        .clicked()
                    {
                        action = Some(1);
                    }
                    if err.kind == FsErrorKind::NotADirectory
                        && ui
                            .add(crate::ui::widgets::icon_text(
                                crate::theme::glyph::OPEN,
                                "Open file",
                            ))
                            .clicked()
                    {
                        action = Some(2);
                    }
                    if needs_sign_in
                        && ui
                            .add(crate::ui::widgets::icon_text(
                                crate::theme::glyph::SIGN_IN,
                                "Sign in…",
                            ))
                            .clicked()
                    {
                        action = Some(3);
                    }
                });
            });
            match action {
                Some(0) => self.pane_mut(s).refresh(),
                Some(1) => self.pane_mut(s).back(1),
                Some(2) => self.open_files(vec![err.path.clone()]),
                Some(3) => self.sign_in(err.path.clone()),
                _ => {}
            }
            return;
        }

        let pane = self.pane(s);
        if pane.is_empty() {
            let loading = matches!(pane.state(), LoadState::Loading);
            let filter = pane.filter().to_owned();
            let total = pane.total();
            let rect = ui.max_rect();
            let bg = ui.interact(rect, ui.scope_id().with("empty-bg"), Sense::click());
            let mut cmd = None;
            bg.context_menu(|ui| {
                for (label, c) in [
                    ("Paste", Cmd::Paste),
                    ("New folder", Cmd::NewFolder),
                    ("Refresh", Cmd::Refresh),
                ] {
                    if ui
                        .add(
                            egui::Button::new(theme::mi(label))
                                .shortcut_text(shortcut_text(ui.ctx(), c)),
                        )
                        .clicked()
                    {
                        cmd = Some(c);
                    }
                }
            });
            if loading {
                crate::ui::widgets::placeholder_rows(ui, "Loading this folder…");
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(rect.height() * 0.2);
                    let (g, msg) = if !filter.is_empty() {
                        (glyph::FILTER, format!("No items match \"{filter}\""))
                    } else if total > 0 {
                        (
                            glyph::INFO,
                            "Only hidden items here — press Ctrl+H to show them".to_owned(),
                        )
                    } else {
                        (glyph::FOLDER, "This folder is empty".to_owned())
                    };
                    ui.label(
                        RichText::new(g.to_string())
                            .font(theme::icon_font(34.0))
                            .color(t.faint),
                    );
                    ui.add_space(10.0);
                    ui.label(RichText::new(msg).color(t.muted));
                });
            }
            if let Some(c) = cmd {
                self.navigation.active = s;
                self.run(c);
            }
            return;
        }
        let id = self.navigation.sides[s].tabs.active().id;
        ui.push_id(("list", id), |ui| self.file_view(ui, s));
    }

    /// Context-menu commands act on the right-clicked selection rather than the current folder.
    pub(crate) fn menu_command(&mut self, s: usize, cmd: Option<Cmd>) {
        let first_dir = self
            .pane(s)
            .selected_entries()
            .find(|e| e.is_dir)
            .map(|e| e.path.clone());
        match cmd {
            None => self.activate(s),
            Some(Cmd::ShowInOtherSide) => {
                if let Some(p) = first_dir {
                    self.navigation.split = true;
                    self.navigate(1 - s, p);
                }
            }
            Some(Cmd::ToggleFavorite) => {
                let first = self
                    .pane(s)
                    .selected_entries()
                    .next()
                    .map(|e| e.path.clone());
                if let Some(p) = first {
                    let at = self.navigation.sides[s]
                        .cursor_rect
                        .unwrap_or(self.presentation.star_rect);
                    self.edit_bookmark(p, at);
                }
            }
            Some(c) => self.run(c),
        }
    }
}

/// One status-bar line: never wraps, so long command output can't push the bar out of shape.
fn notice_label(ui: &mut Ui, text: &str, t: &Theme) {
    let message = crate::ui::message::parse(text);
    ui.add(
        egui::Label::new(
            RichText::new(&message.summary)
                .size(t.small())
                .color(t.warn),
        )
        .truncate()
        .show_tooltip_when_elided(false),
    )
    .on_hover_text(message.details.as_deref().unwrap_or(&message.summary));
}
