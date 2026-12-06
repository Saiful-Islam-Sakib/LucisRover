//! The Settings window: appearance, Folder Options-style toggles and startup behavior. Every
//! change applies immediately and is saved with the session.

use eframe::egui::{
    self, Align, Button, Color32, FontId, Layout, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use lucis_rover_core::format::{DateStyle, SizeUnits};

use crate::{
    app::App,
    fonts,
    settings::{
        AccentSource, Backdrop, ClickMode, Density, FileIcons, FolderTint, GlassLevel, IconSet,
        OpenFolders, Palette, Settings, Startup, ThemeChoice, UiFont, ViewMode, Wallpaper,
    },
    theme::{self, Theme, glyph},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Appearance,
    Files,
    Views,
    Behavior,
    Keyboard,
    Search,
    Startup,
    Plugins,
    Components,
    Updates,
}

impl Page {
    const ALL: [Page; 10] = [
        Page::Appearance,
        Page::Files,
        Page::Views,
        Page::Behavior,
        Page::Keyboard,
        Page::Search,
        Page::Startup,
        Page::Plugins,
        Page::Components,
        Page::Updates,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Files => "Files and folders",
            Page::Views => "Views and sorting",
            Page::Behavior => "Behavior",
            Page::Keyboard => "Keyboard shortcuts",
            Page::Search => "Search",
            Page::Startup => "Startup",
            Page::Plugins => "Plugins",
            Page::Components => "Components",
            Page::Updates => "Updates",
        }
    }

    fn glyph(self) -> char {
        match self {
            Page::Appearance => glyph::VIEW,
            Page::Files => glyph::FOLDER,
            Page::Views => glyph::SORT,
            Page::Behavior => glyph::OPEN,
            Page::Keyboard => glyph::COMMANDS,
            Page::Search => glyph::SEARCH,
            Page::Startup => glyph::HOME,
            Page::Plugins => glyph::PLUGIN,
            Page::Components => glyph::DOWNLOAD,
            Page::Updates => glyph::SYNC,
        }
    }
}

impl App {
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.shortcut_edit = ShortcutEdit::default();
            return;
        }
        let t = Theme::get(ctx);
        let page_id = egui::Id::unique("settings-page");
        let query_id = egui::Id::unique("settings-query");
        let rect_id = egui::Id::unique("settings-rect");
        let mut page: Page = ctx.data(|d| d.get_temp(page_id)).unwrap_or_default();
        let mut query: String = ctx.data(|d| d.get_temp(query_id)).unwrap_or_default();
        let mut open = true;
        let plugin_keys = plugin_shortcuts();
        // While a shortcut is being recorded, every key goes to it (Esc cancels).
        capture_shortcut(
            ctx,
            &mut self.settings,
            &mut self.shortcut_edit,
            &plugin_keys,
        );
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let had_query = !query.is_empty();
        let before = self.settings.clone();
        let mut plugin_action = None;
        let mut update_action = None;
        let backdrop_active = self.backdrop_active();
        let screen = ctx.content_rect();
        let radius = if t.liquid.is_some() {
            t.card_radius() as u8
        } else {
            10
        };
        let nav_fill = match t.liquid {
            Some(_) if t.dark => Color32::from_white_alpha(8),
            Some(_) => Color32::from_white_alpha(70),
            None => t.chrome,
        };
        // Position and size are kept while the app runs; they're clamped to the window.
        let stored: Option<egui::Rect> = ctx.data(|d| d.get_temp(rect_id));
        let first = stored.is_none();
        let mut win = stored.unwrap_or_else(|| default_rect(screen));
        win = clamp_rect(win, screen);
        let size = win.size();
        egui::Window::new("Settings")
            .id(egui::Id::unique("settings-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_pos(win.min)
            .fixed_size(size)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(if t.liquid.is_some() {
                        t.glass_fill()
                    } else {
                        t.surface
                    })
                    .inner_margin(0)
                    .corner_radius(radius),
            )
            .title_bar(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                let full = ui.max_rect();
                // Drag the header to move; double-click it to maximize or restore.
                let head = egui::Rect::from_min_size(full.min, Vec2::new(full.width(), 46.0));
                let drag = ui
                    .interact(
                        head,
                        egui::Id::unique("settings-drag"),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::Grab);
                if drag.dragged() {
                    win = win.translate(drag.drag_delta());
                }
                if drag.double_clicked() {
                    let max = screen.shrink(20.0);
                    win = if (win.width() - max.width()).abs() < 2.0
                        && (win.height() - max.height()).abs() < 2.0
                    {
                        default_rect(screen)
                    } else {
                        max
                    };
                }
                let nav = egui::Rect::from_min_size(full.min, Vec2::new(200.0, size.y));
                ui.painter().rect_filled(
                    nav,
                    egui::CornerRadius {
                        nw: radius,
                        sw: radius,
                        ne: 0,
                        se: 0,
                    },
                    nav_fill,
                );
                ui.painter()
                    .vline(nav.right() + 0.5, nav.y_range(), Stroke::new(1.0, t.line));
                let mut c = ui
                    .new_child(egui::UiBuilder::new().max_rect(nav.shrink2(Vec2::new(10.0, 16.0))));
                c.label(
                    RichText::new("Settings")
                        .font(FontId::new(18.0, fonts::semibold()))
                        .color(t.text),
                );
                c.add_space(12.0);
                let search_box = c.add(
                    egui::TextEdit::singleline(&mut query)
                        .hint_text("Find a setting")
                        .desired_width(f32::INFINITY),
                );
                if first {
                    search_box.request_focus();
                }
                c.add_space(10.0);
                let searching = !query.trim().is_empty();
                for p in Page::ALL {
                    if theme::side_item(&mut c, p.glyph(), p.label(), page == p && !searching, None)
                        .clicked()
                    {
                        page = p;
                        query.clear();
                    }
                }
                c.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    if ui
                        .add(
                            Button::new(RichText::new("Restore defaults").size(t.small() + 1.0))
                                .frame(false),
                        )
                        .on_hover_text("Reset every setting on all pages")
                        .clicked()
                    {
                        let columns = self.settings.columns;
                        self.settings = Settings {
                            columns,
                            ..Settings::default()
                        };
                    }
                });

                let body = egui::Rect::from_min_max(
                    egui::pos2(nav.right() + 1.0, full.top()),
                    egui::pos2(full.right(), full.top() + size.y),
                );
                let close = egui::Rect::from_center_size(
                    egui::pos2(body.right() - 24.0, body.top() + 24.0),
                    Vec2::splat(30.0),
                );
                let mut c = ui.new_child(
                    egui::UiBuilder::new().max_rect(body.shrink2(Vec2::new(28.0, 20.0))),
                );
                c.label(
                    RichText::new(if searching {
                        "Search results"
                    } else {
                        page.label()
                    })
                    .font(FontId::new(20.0, fonts::semibold()))
                    .color(t.text),
                );
                c.add_space(12.0);
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut c, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let content = self.content.shared().cloned();
                        let pages: Vec<Page> = if searching {
                            Page::ALL.to_vec()
                        } else {
                            vec![page]
                        };
                        filter_begin(if searching { &query } else { "" });
                        for p in pages {
                            filter_page(p.label());
                            let s = &mut self.settings;
                            match p {
                                Page::Appearance => appearance(ui, s, &t, backdrop_active),
                                Page::Files => files(ui, s, &t),
                                Page::Views => views(ui, s, &t),
                                Page::Behavior => behavior(ui, s, &t),
                                Page::Keyboard => keyboard(ui, s, &t, &mut self.shortcut_edit),
                                Page::Search => {
                                    if search(ui, s, &t, content.as_deref()) {
                                        self.content.rebuild();
                                    }
                                }
                                Page::Startup => startup(ui, s, &t),
                                Page::Plugins => {
                                    if let Some(a) = plugins_page(ui, s, &t, &self.plugins.all) {
                                        plugin_action = Some(a);
                                    }
                                }
                                Page::Components => components_page(ui, &t, &self.components),
                                Page::Updates => {
                                    if let Some(a) = updates_page(ui, s, &t, &self.updater) {
                                        update_action = Some(a);
                                    }
                                }
                            }
                        }
                        let matched = filter_end();
                        if searching && matched == 0 {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(format!("No settings match \"{}\".", query.trim()))
                                    .color(t.muted),
                            );
                        }
                        ui.add_space(12.0);
                    });
                let mut cc = ui.new_child(egui::UiBuilder::new().max_rect(close));
                if theme::icon_button(&mut cc, glyph::CLOSE, true)
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    self.settings_open = false;
                }
                win = resize_grips(ui, full, win, &t);
            });
        ctx.data_mut(|d| {
            d.insert_temp(rect_id, win);
            d.insert_temp(query_id, query.clone());
        });
        ctx.data_mut(|d| d.insert_temp(page_id, page));
        if esc && had_query {
            ctx.data_mut(|d| d.insert_temp(query_id, String::new()));
        } else if !open || esc {
            self.settings_open = false;
            ctx.data_mut(|d| d.remove_temp::<String>(query_id));
        }
        if let Some(a) = plugin_action {
            self.plugin_page_action(a);
        }
        if let Some(a) = update_action {
            self.update_page_action(a);
        }
        if self.settings != before {
            self.apply_settings(ctx);
            // A new default view applies to tabs that don't have a remembered view yet.
            if self.settings.default_view != before.default_view {
                for side in &mut self.sides {
                    for tab in side.tabs.iter_mut() {
                        tab.view = self.settings.default_view;
                    }
                }
            }
        }
    }
}

fn plugins_page(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    all: &[lucis_rover_plugins::Plugin],
) -> Option<crate::plugins_ui::PageAction> {
    use crate::plugins_ui::PageAction;
    let mut action = None;
    let intro = shown(
        ui,
        t,
        "plugins trust sandbox webassembly open plugins folder reload install sample plugins",
    );
    if intro {
        egui::Frame::new()
            .fill(theme::mix(t.card_fill(), t.warn, 0.12))
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "Plugins can run programs on your PC, so only turn on plugins you trust. \
                     Previews and columns written in WebAssembly run sandboxed: they can't \
                     touch files, the network or other programs.",
                    )
                    .size(t.small())
                    .color(t.text),
                );
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if crate::search_ui::ghost_button(
                ui,
                t,
                Some(glyph::FOLDER),
                "Open plugins folder",
                false,
            )
            .clicked()
            {
                action = Some(PageAction::OpenFolder);
            }
            if crate::search_ui::ghost_button(ui, t, Some(glyph::REFRESH), "Reload", false)
                .on_hover_text("Look for new or changed plugins")
                .clicked()
            {
                action = Some(PageAction::Reload);
            }
            if crate::search_ui::ghost_button(
                ui,
                t,
                Some(glyph::PLUGIN),
                "Install sample plugins",
                false,
            )
            .on_hover_text("Copy five example plugins into the plugins folder and turn them on")
            .clicked()
            {
                action = Some(PageAction::InstallSamples);
            }
        });
    }
    section(ui, "INSTALLED", t);
    if all.is_empty() && !filtering() {
        ui.label(
            RichText::new(
                "No plugins yet. Put each plugin in its own folder (with a plugin.toml) inside \
                 the plugins folder, or install the samples to see how they work.",
            )
            .size(t.small())
            .color(t.muted),
        );
    }
    for p in all {
        let id = p.id();
        let m = &p.manifest;
        let (name, desc) = match m {
            Some(m) => (format!("{}  {}", m.name, m.version), {
                let mut parts = Vec::new();
                if !m.actions.is_empty() {
                    parts.push(plural(m.actions.len(), "action"));
                }
                if !m.previews.is_empty() {
                    parts.push("previews".to_owned());
                }
                if !m.columns.is_empty() {
                    parts.push(plural(m.columns.len(), "column"));
                }
                let by = if m.author.is_empty() {
                    String::new()
                } else {
                    format!("By {}. ", m.author)
                };
                format!("{}\n{by}Adds: {}", m.description, parts.join(", "))
            }),
            None => (id.clone(), String::new()),
        };
        let error = p.error.clone();
        if !shown(ui, t, &format!("{name} {desc}")) {
            continue;
        }
        let mut on = s.plugins_enabled.contains(&id);
        let was = on;
        egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::paint_glyph(
                        ui,
                        ui.cursor().min + Vec2::new(9.0, 11.0),
                        glyph::PLUGIN,
                        16.0,
                        t.accent,
                    );
                    ui.add_space(28.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 80.0).max(180.0));
                        ui.label(RichText::new(&name).color(t.text).strong());
                        if !desc.is_empty() {
                            ui.label(RichText::new(&desc).size(t.small()).color(t.muted));
                        }
                        if let Some(e) = &error {
                            ui.label(RichText::new(e).size(t.small()).color(t.danger));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(error.is_none(), |ui| switch(ui, &mut on, t));
                    });
                });
            });
        if on != was {
            if on {
                s.plugins_enabled.push(id);
            } else {
                s.plugins_enabled.retain(|x| *x != id);
            }
        }
    }
    action
}

fn components_page(ui: &mut Ui, t: &Theme, comps: &crate::components::Components) {
    use crate::components::Comp;
    comps.detect(false);
    let (info, available, busy, message, detected, checked) = {
        let s = comps.state.lock().unwrap();
        (
            s.info.clone(),
            s.available.clone(),
            s.busy.clone(),
            s.message.clone(),
            s.detected,
            s.checked_updates,
        )
    };
    if shown(
        ui,
        t,
        "components programs tools install update check for updates winget",
    ) {
        ui.label(
            RichText::new(
                "Optional programs that some features use. They're installed and updated with \
                 winget, Windows' package manager; items marked with a shield ask for \
                 administrator rights.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(busy.is_none(), |ui| {
                if crate::search_ui::ghost_button(
                    ui,
                    t,
                    Some(glyph::REFRESH),
                    "Check for updates",
                    false,
                )
                .clicked()
                {
                    comps.check_updates();
                }
                let n = available
                    .keys()
                    .filter(|c| info.get(c).is_some_and(|i| i.installed()))
                    .count();
                if n > 0
                    && crate::search_ui::ghost_button(
                        ui,
                        t,
                        Some(glyph::DOWNLOAD),
                        &format!("Update all ({n})"),
                        false,
                    )
                    .clicked()
                {
                    comps.update_all();
                }
            });
        });
        if let Some(b) = &busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(b).size(t.small()).color(t.text));
            });
        } else if let Some(m) = &message {
            let (text, color) = match m {
                Ok(m) => (m.as_str(), t.muted),
                Err(e) => (e.as_str(), t.danger),
            };
            if !text.is_empty() {
                ui.label(RichText::new(text).size(t.small()).color(color));
            }
        }
    }
    section(ui, "COMPONENTS", t);
    for c in Comp::ALL {
        let i = info.get(&c).cloned().unwrap_or_default();
        let status = if !detected {
            "Checking…".to_owned()
        } else if let Some(v) = available.get(&c).filter(|_| i.installed()) {
            format!(
                "Update available: {} → {v}",
                i.version.as_deref().unwrap_or("installed")
            )
        } else if i.installed() {
            let v = i
                .version
                .as_deref()
                .map(|v| format!("Version {v}"))
                .unwrap_or_else(|| "Installed".to_owned());
            let up = if checked { " · up to date" } else { "" };
            let b = if i.bundled {
                " · included with the app"
            } else {
                ""
            };
            format!("{v}{b}{up}")
        } else {
            "Not installed".to_owned()
        };
        let desc = format!("{}\n{status}", c.purpose());
        row(ui, t, c.label(), &desc, |ui| {
            let action = if !i.installed() {
                Some("Install")
            } else if available.contains_key(&c) {
                Some("Update")
            } else {
                None
            };
            if let Some(a) = action {
                let b = ui.add_enabled(busy.is_none() && detected, Button::new(a));
                let b = if c.needs_admin() {
                    b.on_hover_text("Windows will ask for administrator permission")
                } else {
                    b
                };
                if b.clicked() {
                    comps.install(c);
                }
            }
            if action.is_some() && c.needs_admin() {
                theme::paint_glyph(
                    ui,
                    ui.cursor().right_center() - Vec2::new(10.0, 0.0),
                    glyph::SHIELD,
                    12.0,
                    t.faint,
                );
                ui.add_space(20.0);
            }
        });
    }
    section(ui, "WINDOWS SETTINGS", t);
    if shown(ui, t, "long paths 260 characters MAX_PATH LongPathsEnabled") {
        let on = crate::components::long_paths_enabled();
        let desc = if on {
            "On: paths longer than 260 characters work here and in other programs."
        } else {
            "Off: Lucis Rover still handles long paths itself, but programs it opens them in may fail."
        };
        row(ui, t, "Long paths", desc, |ui| {
            if !on {
                if ui
                    .add_enabled(busy.is_none(), Button::new("Turn on"))
                    .on_hover_text("Windows will ask for administrator permission")
                    .clicked()
                {
                    comps.enable_long_paths();
                }
                theme::paint_glyph(
                    ui,
                    ui.cursor().right_center() - Vec2::new(10.0, 0.0),
                    glyph::SHIELD,
                    12.0,
                    t.faint,
                );
                ui.add_space(20.0);
            }
        });
    }
}

pub(crate) enum UpdateAction {
    Check,
    Install,
    Restart,
    /// Make this version the one that starts (and restore its settings?), then restart.
    Switch(String, bool),
    /// The newest app plus every component update.
    Everything,
}

impl App {
    fn update_page_action(&mut self, a: UpdateAction) {
        let source = crate::update::Source::from_settings(&self.settings);
        let installed = crate::update::layout().is_some();
        match a {
            UpdateAction::Check => self.updater.check(source, false, false),
            UpdateAction::Install => self.updater.check(source, true, false),
            UpdateAction::Everything => {
                self.updater.check(source, installed, false);
                self.components.update_all();
            }
            UpdateAction::Restart => self.restart_app(),
            UpdateAction::Switch(v, restore) => match crate::update::switch_to(&v, restore) {
                Ok(()) => self.restart_app(),
                Err(e) => self.notify(e),
            },
        }
    }
}

fn updates_page(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    up: &crate::update::Updater,
) -> Option<UpdateAction> {
    use crate::{
        settings::{UpdateCheck, UpdateSource},
        update,
    };
    let mut action = None;
    let installed = update::layout().is_some();
    let (busy, message, available, ready, checked) = {
        let st = up.state.lock().unwrap();
        (
            st.busy.clone(),
            st.message.clone(),
            st.available.clone(),
            st.ready.clone(),
            st.checked,
        )
    };
    if shown(
        ui,
        t,
        "updates version check for updates install restart update everything latest new",
    ) {
        egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!("Lucis Rover {}", update::VERSION))
                        .font(FontId::new(16.0, fonts::semibold()))
                        .color(t.text),
                );
                let status = if let Some(v) = &ready {
                    format!("Version {v} is installed. Restart to start using it.")
                } else if let Some(m) = &available {
                    format!("Version {} is available.", m.version)
                } else if checked && matches!(message, Some(Ok(_))) {
                    "You have the latest version.".to_owned()
                } else if installed {
                    "Updates are verified against the publisher's signature before they're \
                     installed."
                        .to_owned()
                } else {
                    "This is a development or portable copy: it can check for updates, but \
                     installing them and rolling back need the installed app."
                        .to_owned()
                };
                ui.label(RichText::new(status).size(t.small()).color(t.muted));
                if let Some(m) = available.as_ref().filter(|_| ready.is_none())
                    && !m.notes.trim().is_empty()
                {
                    let notes: String = m.notes.trim().chars().take(700).collect();
                    ui.add_space(4.0);
                    ui.label(RichText::new(notes).size(t.small()).color(t.text));
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(busy.is_none(), |ui| {
                        use crate::search_ui::ghost_button;
                        if ready.is_some() {
                            if ghost_button(ui, t, Some(glyph::REFRESH), "Restart now", false)
                                .clicked()
                            {
                                action = Some(UpdateAction::Restart);
                            }
                        } else if let Some(m) = available.as_ref().filter(|_| installed)
                            && ghost_button(
                                ui,
                                t,
                                Some(glyph::DOWNLOAD),
                                &format!("Install {}", m.version),
                                false,
                            )
                            .clicked()
                        {
                            action = Some(UpdateAction::Install);
                        }
                        if ghost_button(ui, t, Some(glyph::SYNC), "Check for updates", false)
                            .clicked()
                        {
                            action = Some(UpdateAction::Check);
                        }
                        if ghost_button(ui, t, Some(glyph::DOWNLOAD), "Update everything", false)
                            .on_hover_text(
                                "Install the newest Lucis Rover and update every component \
                                 listed in Settings › Components",
                            )
                            .clicked()
                        {
                            action = Some(UpdateAction::Everything);
                        }
                    });
                });
                if let Some(b) = &busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(b).size(t.small()).color(t.text));
                    });
                } else if let Some(Err(e)) = &message {
                    ui.label(RichText::new(e).size(t.small()).color(t.danger));
                }
            });
    }

    section(ui, "UPDATE SOURCE", t);
    choice(
        ui,
        t,
        "Get updates from",
        "Where new versions are published",
        &mut s.update_source,
        &[
            (UpdateSource::GitHub, "GitHub Releases"),
            (UpdateSource::Custom, "Web address or folder"),
        ],
    );
    let (title, desc, hint, value) = match s.update_source {
        UpdateSource::GitHub => (
            "GitHub repository",
            "owner/name of the repository whose latest release is used",
            if update::DEFAULT_REPO.is_empty() {
                "owner/name"
            } else {
                update::DEFAULT_REPO
            },
            &mut s.update_repo,
        ),
        UpdateSource::Custom => (
            "Address or folder",
            "A web address or folder (a network share works too) that holds update.json and \
             the package",
            r"https://… or \\server\share\LucisRover",
            &mut s.update_custom,
        ),
    };
    row(ui, t, title, desc, |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(220.0),
        );
    });

    section(ui, "WHEN TO UPDATE", t);
    cards(
        ui,
        t,
        &mut s.update_check,
        &[
            (UpdateCheck::Notify, "Tell me", "Check at startup, then ask"),
            (
                UpdateCheck::Auto,
                "Automatically",
                "Install quietly; opens on next start",
            ),
            (
                UpdateCheck::Manual,
                "Only when I ask",
                "Never check by itself",
            ),
        ],
    );
    row(
        ui,
        t,
        "Previous versions to keep",
        "Older versions stay installed so you can roll back. Extra ones are removed at the next \
         start.",
        |ui| {
            ui.add(egui::Slider::new(&mut s.keep_versions, 1..=10));
        },
    );

    section(ui, "ROLL BACK", t);
    if !installed {
        if shown(ui, t, "roll back rollback previous version") {
            ui.label(
                RichText::new("Rolling back is available in the installed app.")
                    .size(t.small())
                    .color(t.muted),
            );
        }
        return action;
    }
    let restore_id = egui::Id::unique("rollback-restore");
    let pending_id = egui::Id::unique("rollback-pending");
    let mut restore: bool = ui.data(|d| d.get_temp(restore_id)).unwrap_or(true);
    let mut pending: Option<String> = ui.data(|d| d.get_temp(pending_id)).flatten();
    toggle(
        ui,
        t,
        "Restore settings too",
        "Bring back the settings that were in use with that version. Your current settings are \
         saved first, so switching forward again can restore them.",
        &mut restore,
    );
    for v in update::installed() {
        let mut parts = Vec::new();
        if v.running {
            parts.push("Running now");
        } else if v.selected {
            parts.push("Opens next time");
        }
        parts.push(if v.failed {
            "Failed to start"
        } else if v.started_ok {
            "Started fine before"
        } else {
            "Not started yet"
        });
        if v.has_backup {
            parts.push("Settings saved");
        }
        let older = lucis_rover_launcher::cmp_versions(&v.version, update::VERSION)
            == std::cmp::Ordering::Less;
        row(
            ui,
            t,
            &format!("Lucis Rover {}", v.version),
            &parts.join(" · "),
            |ui| {
                if v.running && v.selected {
                    return;
                }
                if pending.as_deref() == Some(v.version.as_str()) {
                    if ui.button("Cancel").clicked() {
                        pending = None;
                    }
                    if ui
                        .button(RichText::new("Restart and switch").color(t.accent))
                        .clicked()
                    {
                        action = Some(UpdateAction::Switch(v.version.clone(), restore));
                        pending = None;
                    }
                } else if ui
                    .add_enabled(
                        busy.is_none(),
                        Button::new(if older {
                            "Roll back"
                        } else {
                            "Use this version"
                        }),
                    )
                    .clicked()
                {
                    pending = Some(v.version.clone());
                }
            },
        );
    }
    ui.data_mut(|d| {
        d.insert_temp(restore_id, restore);
        d.insert_temp(pending_id, pending);
    });
    action
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

// ---- search filter --------------------------------------------------------------------

/// While the Settings search box has text, every page is drawn in turn and only the rows that
/// match are shown, each group under its page and section name.
#[derive(Default)]
struct Filter {
    words: Vec<String>,
    page: String,
    section: String,
    heading_drawn: bool,
    matches: usize,
}

thread_local! {
    static FILTER: std::cell::RefCell<Filter> = Default::default();
}

fn filter_begin(query: &str) {
    FILTER.set(Filter {
        words: query.split_whitespace().map(str::to_lowercase).collect(),
        ..Default::default()
    });
}

fn filter_page(page: &str) {
    FILTER.with_borrow_mut(|f| {
        f.page = page.to_owned();
        f.section.clear();
        f.heading_drawn = false;
    });
}

/// Ends filtering and returns how many items matched.
fn filter_end() -> usize {
    FILTER.with_borrow_mut(|f| {
        f.words.clear();
        std::mem::take(&mut f.matches)
    })
}

fn filtering() -> bool {
    FILTER.with_borrow(|f| !f.words.is_empty())
}

fn matches(words: &[String], hay: &str) -> bool {
    let hay = hay.to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// Whether an item described by `text` should be drawn. When filtering, the first match on a
/// page also draws the "Page › Section" heading.
fn shown(ui: &mut Ui, t: &Theme, text: &str) -> bool {
    let heading = FILTER.with_borrow_mut(|f| {
        if f.words.is_empty() {
            return Some(None);
        }
        let hay = format!("{} {} {text}", f.page, f.section);
        if !matches(&f.words, &hay) {
            return None;
        }
        f.matches += 1;
        let h = if f.heading_drawn {
            None
        } else {
            f.heading_drawn = true;
            Some(f.page.clone())
        };
        Some(h.map(|p| {
            if f.section.is_empty() {
                p
            } else {
                format!("{p}  ›  {}", f.section)
            }
        }))
    });
    match heading {
        None => false,
        Some(h) => {
            if let Some(h) = h {
                ui.add_space(10.0);
                ui.label(RichText::new(h).size(t.small()).color(t.muted).strong());
                ui.add_space(2.0);
            }
            true
        }
    }
}

// ---- window geometry ------------------------------------------------------------------

const MIN_SIZE: Vec2 = Vec2::new(620.0, 420.0);

fn default_rect(screen: egui::Rect) -> egui::Rect {
    let size = Vec2::new(760.0, 560.0).min(screen.size() - Vec2::splat(40.0));
    egui::Rect::from_center_size(screen.center(), size.max(Vec2::splat(200.0)))
}

/// Keeps the window at least the minimum size, no larger than the app, and on screen.
fn clamp_rect(r: egui::Rect, screen: egui::Rect) -> egui::Rect {
    let max = (screen.size() - Vec2::splat(16.0)).max(Vec2::splat(200.0));
    let size = r.size().max(MIN_SIZE.min(max)).min(max);
    let mut min = r.min;
    min.x = min.x.clamp(
        screen.left() + 8.0,
        (screen.right() - size.x - 8.0).max(screen.left()),
    );
    min.y = min.y.clamp(
        screen.top() + 8.0,
        (screen.bottom() - size.y - 8.0).max(screen.top()),
    );
    egui::Rect::from_min_size(min, size)
}

/// Invisible grips on the right and bottom edges plus a visible corner grip.
fn resize_grips(ui: &mut Ui, full: egui::Rect, mut win: egui::Rect, t: &Theme) -> egui::Rect {
    let edge = 6.0;
    let grips = [
        (
            "settings-grip-r",
            egui::Rect::from_min_max(
                egui::pos2(full.right() - edge, full.top() + 46.0),
                egui::pos2(full.right(), full.bottom() - 16.0),
            ),
            Vec2::new(1.0, 0.0),
            egui::CursorIcon::ResizeHorizontal,
        ),
        (
            "settings-grip-b",
            egui::Rect::from_min_max(
                egui::pos2(full.left() + 16.0, full.bottom() - edge),
                egui::pos2(full.right() - 16.0, full.bottom()),
            ),
            Vec2::new(0.0, 1.0),
            egui::CursorIcon::ResizeVertical,
        ),
        (
            "settings-grip-c",
            egui::Rect::from_min_max(full.max - Vec2::splat(16.0), full.max),
            Vec2::new(1.0, 1.0),
            egui::CursorIcon::ResizeNwSe,
        ),
    ];
    for (id, rect, axis, cursor) in grips {
        let r = ui
            .interact(rect, egui::Id::unique(id), Sense::drag())
            .on_hover_cursor(cursor);
        if r.dragged() {
            let d = r.drag_delta() * axis;
            win.max += d;
        }
        if id == "settings-grip-c" {
            let color = if r.hovered() || r.dragged() {
                t.muted
            } else {
                t.faint
            };
            for i in 1..=3 {
                let o = i as f32 * 3.5;
                ui.painter().line_segment(
                    [
                        egui::pos2(full.right() - 3.0 - o, full.bottom() - 3.0),
                        egui::pos2(full.right() - 3.0, full.bottom() - 3.0 - o),
                    ],
                    Stroke::new(1.0, color),
                );
            }
        }
    }
    win
}

// ---- building blocks ------------------------------------------------------------------

fn section(ui: &mut Ui, title: &str, t: &Theme) {
    if filtering() {
        FILTER.with_borrow_mut(|f| f.section = title.to_owned());
        return;
    }
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(t.small()).color(t.muted).strong());
    ui.add_space(2.0);
}

/// One setting row: title and description on the left, a control on the right.
fn row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    if !shown(ui, t, &format!("{title} {desc}")) {
        return;
    }
    let frame = egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius() as u8)
        .inner_margin(egui::Margin::symmetric(14, 10));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 200.0).max(180.0));
                ui.label(RichText::new(title).color(t.text));
                if !desc.is_empty() {
                    ui.label(RichText::new(desc).size(t.small()).color(t.muted));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        });
    });
}

fn switch(ui: &mut Ui, on: &mut bool, t: &Theme) {
    let size = Vec2::new(40.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let k = ui.ctx().animate_bool(resp.id, *on);
    let fill = if *on { t.accent } else { Color32::TRANSPARENT };
    let stroke = if *on {
        Stroke::NONE
    } else {
        Stroke::new(1.0, t.muted)
    };
    ui.painter()
        .rect(rect, 10, fill, stroke, egui::StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, k);
    let knob = if *on { t.on_accent() } else { t.muted };
    ui.painter().circle_filled(
        egui::pos2(x, rect.center().y),
        if resp.hovered() { 6.0 } else { 5.0 },
        knob,
    );
}

fn toggle(ui: &mut Ui, t: &Theme, title: &str, desc: &str, on: &mut bool) {
    row(ui, t, title, desc, |ui| switch(ui, on, t));
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    row(ui, t, title, desc, |ui| {
        let current = options
            .iter()
            .find(|(v, _)| v == value)
            .map(|(_, l)| *l)
            .unwrap_or("");
        egui::ComboBox::from_id_salt(title)
            .selected_text(current)
            .width(170.0)
            .show_ui(ui, |ui| {
                for (v, l) in options {
                    ui.selectable_value(value, *v, *l);
                }
            });
    });
}

/// Large selectable cards, used for theme and density.
fn cards<T: Copy + PartialEq>(ui: &mut Ui, t: &Theme, value: &mut T, options: &[(T, &str, &str)]) {
    let words: Vec<String> = options.iter().map(|(_, l, d)| format!("{l} {d}")).collect();
    if !shown(ui, t, &words.join(" ")) {
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let w = ((ui.available_width() - 10.0 * (options.len() as f32 - 1.0))
            / options.len() as f32)
            .max(120.0);
        for (v, label, desc) in options {
            let sel = v == value;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 64.0), Sense::click());
            let fill = if sel {
                t.accent_soft
            } else if resp.hovered() {
                t.hover
            } else {
                t.card_fill()
            };
            let stroke = if sel {
                Stroke::new(1.5, t.accent)
            } else {
                Stroke::new(1.0, t.line)
            };
            ui.painter().rect(
                rect,
                t.card_radius(),
                fill,
                stroke,
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                rect.left_top() + Vec2::new(14.0, 14.0),
                egui::Align2::LEFT_TOP,
                *label,
                FontId::new(t.font, fonts::semibold()),
                t.text,
            );
            ui.painter().text(
                rect.left_top() + Vec2::new(14.0, 36.0),
                egui::Align2::LEFT_TOP,
                *desc,
                FontId::proportional(t.small()),
                t.muted,
            );
            if resp.clicked() {
                *value = *v;
            }
        }
    });
}

const ACCENT_PRESETS: [[u8; 3]; 8] = [
    [0x3b, 0x82, 0xf6],
    [0x8b, 0x5c, 0xf6],
    [0xec, 0x48, 0x99],
    [0xef, 0x44, 0x44],
    [0xf5, 0x9e, 0x0b],
    [0x22, 0xc5, 0x5e],
    [0x14, 0xb8, 0xa6],
    [0x64, 0x74, 0x8b],
];

/// A color button plus preset dots (right-to-left row).
fn color_picker(ui: &mut Ui, t: &Theme, color: &mut [u8; 3]) {
    ui.color_edit_button_srgb(color);
    ui.add_space(6.0);
    for c in ACCENT_PRESETS.iter().rev() {
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
        let col = Color32::from_rgb(c[0], c[1], c[2]);
        ui.painter().circle_filled(r.center(), 9.0, col);
        if *color == *c {
            ui.painter()
                .circle_stroke(r.center(), 9.5, Stroke::new(2.0, t.text));
        }
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *color = *c;
        }
    }
}

/// A setting row with a slider; returns whether the value changed.
fn slider_row(
    ui: &mut Ui,
    t: &Theme,
    title: &str,
    desc: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> bool {
    let mut changed = false;
    row(ui, t, title, desc, |ui| {
        ui.spacing_mut().slider_width = 150.0;
        changed = ui
            .add(egui::Slider::new(value, range).suffix(suffix))
            .changed();
    });
    changed
}

/// Liquid Glass: preset, wallpaper, material sliders, Clear/Tinted and corner radius.
fn liquid_glass(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    let before = s.glass;
    choice(
        ui,
        t,
        "Glass",
        "Floating translucent panels over a soft wallpaper. Presets set the sliders below; \
         Off is the classic flat look",
        &mut s.glass,
        &[
            (GlassLevel::Off, "Off"),
            (GlassLevel::Subtle, "Subtle"),
            (GlassLevel::Balanced, "Balanced"),
            (GlassLevel::Strong, "Strong"),
            (GlassLevel::Custom, "Custom"),
        ],
    );
    if s.glass != before
        && let Some([tr, fr, rim, sh]) = s.glass.preset()
    {
        s.glass_transparency = tr;
        s.glass_frost = fr;
        s.glass_rim = rim;
        s.glass_shadow = sh;
    }
    if s.glass == GlassLevel::Off {
        return;
    }
    wallpapers(ui, s, t);
    slider_row(
        ui,
        t,
        "Wallpaper brightness",
        "Dim or lighten the colors behind the glass",
        &mut s.wallpaper_brightness,
        30..=150,
        "%",
    );
    let mut custom = false;
    custom |= slider_row(
        ui,
        t,
        "Transparency",
        "How much of the wallpaper shows through panels",
        &mut s.glass_transparency,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Frost",
        "A milky haze that softens what is behind the glass",
        &mut s.glass_frost,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Edge highlight",
        "The light catching the rim of each panel",
        &mut s.glass_rim,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Shadow depth",
        "How far panels seem to float above the wallpaper",
        &mut s.glass_shadow,
        0..=100,
        "%",
    );
    if custom {
        s.glass = GlassLevel::Custom;
    }
    choice(
        ui,
        t,
        "Glass style",
        "Clear shows the wallpaper as it is; Tinted colors the glass, like iOS",
        &mut s.glass_tinted,
        &[(false, "Clear"), (true, "Tinted")],
    );
    if s.glass_tinted {
        row(ui, t, "Tint color", "Pick a color or a preset", |ui| {
            color_picker(ui, t, &mut s.glass_tint);
        });
        slider_row(
            ui,
            t,
            "Tint strength",
            "How strongly the glass takes on the tint",
            &mut s.glass_tint_strength,
            0..=100,
            "%",
        );
    }
    slider_row(
        ui,
        t,
        "Corner radius",
        "Rounding of panels and dialogs; buttons and fields use half. Windows 11 uses 8 px",
        &mut s.corner_radius,
        0..=16,
        " px",
    );
}

/// Wallpaper swatches for Liquid Glass: the gradient with a small glass card on it.
fn wallpapers(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    row(ui, t, "Wallpaper", "The colors behind the glass", |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for w in Wallpaper::ALL {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(64.0, 44.0), Sense::click());
            let mut mesh = egui::Mesh::default();
            let n = 8;
            for j in 0..=n {
                for i in 0..=n {
                    let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                    mesh.colored_vertex(
                        egui::pos2(
                            rect.left() + u * rect.width(),
                            rect.top() + v * rect.height(),
                        ),
                        crate::theme::wallpaper_shade(
                            w,
                            t.dark,
                            s.wallpaper_brightness as f32 / 100.0,
                            u,
                            v,
                        ),
                    );
                }
            }
            for j in 0..n {
                for i in 0..n {
                    let a = (j * (n + 1) + i) as u32;
                    let b = (n + 1) as u32;
                    mesh.add_triangle(a, a + 1, a + b);
                    mesh.add_triangle(a + 1, a + b + 1, a + b);
                }
            }
            let p = ui.painter().with_clip_rect(rect);
            p.add(egui::Shape::mesh(mesh));
            let stroke = if s.wallpaper == w {
                Stroke::new(2.0, t.accent)
            } else if resp.hovered() {
                Stroke::new(1.0, t.faint)
            } else {
                Stroke::new(1.0, t.line)
            };
            ui.painter()
                .rect_stroke(rect, 8, stroke, egui::StrokeKind::Outside);
            if resp
                .on_hover_text(w.label())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                s.wallpaper = w;
            }
        }
    });
}

/// Color-scheme swatches: a miniature window in each scheme's colors.
fn palettes(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    let names: Vec<&str> = Palette::ALL.iter().map(|p| p.label()).collect();
    if !shown(ui, t, &format!("color scheme palette {}", names.join(" "))) {
        return;
    }
    let per_row = 4;
    let gap = 10.0;
    let w = ((ui.available_width() - gap * (per_row as f32 - 1.0)) / per_row as f32).max(90.0);
    for chunk in Palette::ALL.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &p in chunk {
                let pt = Theme::build(crate::theme::Look {
                    dark: t.dark,
                    density: Density::Compact,
                    palette: p,
                    accent: None,
                    folder: FolderTint::Classic,
                    opacity: 1.0,
                    gloss: s.gloss as f32 / 100.0,
                    backdrop: false,
                    simple_icons: false,
                    glass: crate::settings::GlassLevel::Off,
                    wallpaper: Default::default(),
                    tuning: Default::default(),
                });
                let sel = s.palette == p;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 86.0), Sense::click());
                let stroke = if sel {
                    Stroke::new(2.0, t.accent)
                } else if resp.hovered() {
                    Stroke::new(1.0, t.faint)
                } else {
                    Stroke::new(1.0, t.line)
                };
                let preview = egui::Rect::from_min_max(
                    rect.min + Vec2::splat(6.0),
                    egui::pos2(rect.right() - 6.0, rect.bottom() - 26.0),
                );
                let p_ = ui.painter();
                p_.rect_filled(rect, 8, t.card_fill());
                p_.rect_filled(preview, 5, pt.surface);
                let side = egui::Rect::from_min_max(
                    preview.min,
                    egui::pos2(preview.left() + preview.width() * 0.32, preview.bottom()),
                );
                p_.rect_filled(
                    side,
                    egui::CornerRadius {
                        nw: 5,
                        sw: 5,
                        ne: 0,
                        se: 0,
                    },
                    pt.chrome,
                );
                for i in 0..3 {
                    let y = preview.top() + 10.0 + i as f32 * 11.0;
                    let x0 = side.right() + 8.0;
                    let color = if i == 0 { pt.selected } else { pt.hover };
                    p_.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x0 - 3.0, y - 4.0),
                            egui::pos2(preview.right() - 6.0, y + 4.0),
                        ),
                        2,
                        color,
                    );
                    p_.rect_filled(
                        egui::Rect::from_min_size(egui::pos2(x0, y - 1.5), Vec2::new(24.0, 3.0)),
                        1,
                        pt.text.gamma_multiply(0.6),
                    );
                }
                p_.circle_filled(
                    egui::pos2(side.left() + 9.0, side.top() + 10.0),
                    3.5,
                    pt.accent,
                );
                p_.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(side.left() + 6.0, side.top() + 20.0),
                        Vec2::new(side.width() - 12.0, 3.0),
                    ),
                    1,
                    pt.muted.gamma_multiply(0.7),
                );
                p_.text(
                    egui::pos2(rect.left() + 10.0, rect.bottom() - 13.0),
                    egui::Align2::LEFT_CENTER,
                    p.label(),
                    FontId::proportional(t.small() + 0.5),
                    if sel { t.accent } else { t.text },
                );
                p_.rect_stroke(rect, 8, stroke, egui::StrokeKind::Inside);
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    s.palette = p;
                }
            }
        });
        ui.add_space(4.0);
    }
}

// ---- pages ----------------------------------------------------------------------------

fn appearance(ui: &mut Ui, s: &mut Settings, t: &Theme, backdrop_active: bool) {
    section(ui, "Theme", t);
    cards(
        ui,
        t,
        &mut s.theme,
        &[
            (ThemeChoice::System, "System", "Follow Windows"),
            (ThemeChoice::Light, "Light", "Bright surfaces"),
            (ThemeChoice::Dark, "Dark", "Easy on the eyes"),
        ],
    );
    section(ui, "Color scheme", t);
    palettes(ui, s, t);
    section(ui, "Colors", t);
    choice(
        ui,
        t,
        "Accent color",
        "Highlights, selection and the active item",
        &mut s.accent,
        &[
            (AccentSource::Palette, "From color scheme"),
            (AccentSource::Windows, "Windows accent"),
            (AccentSource::Custom, "Custom"),
        ],
    );
    if s.accent == AccentSource::Custom {
        row(ui, t, "Custom accent", "Pick a color or a preset", |ui| {
            color_picker(ui, t, &mut s.accent_color);
        });
    }
    choice(
        ui,
        t,
        "Folder color",
        "Color of folder icons",
        &mut s.folder_tint,
        &[
            (FolderTint::Classic, "Classic yellow"),
            (FolderTint::Accent, "Accent color"),
            (FolderTint::Neutral, "Neutral gray"),
        ],
    );
    section(ui, "Liquid Glass", t);
    liquid_glass(ui, s, t);
    section(ui, "Window", t);
    choice(
        ui,
        t,
        "Backdrop material",
        if s.backdrop != Backdrop::None && !backdrop_active {
            "Not available: needs Windows 11 version 22H2 or later"
        } else {
            "Let the desktop's colors tint the tab bar and sidebar (Windows 11)"
        },
        &mut s.backdrop,
        &[
            (Backdrop::None, "None"),
            (Backdrop::Mica, "Mica"),
            (Backdrop::MicaAlt, "Mica Alt"),
            (Backdrop::Acrylic, "Acrylic"),
        ],
    );
    row(
        ui,
        t,
        "Background opacity",
        "See the desktop or backdrop through the window; text stays solid",
        |ui| {
            ui.spacing_mut().slider_width = 150.0;
            ui.add(egui::Slider::new(&mut s.opacity, 50..=100).suffix("%"));
        },
    );
    row(
        ui,
        t,
        "Gloss",
        "Glass menus and popups plus a sheen on selections, buttons and tabs; 0% is matte",
        |ui| {
            ui.spacing_mut().slider_width = 150.0;
            ui.add(egui::Slider::new(&mut s.gloss, 0..=100).suffix("%"));
        },
    );
    section(ui, "Text and icons", t);
    let fonts: Vec<(UiFont, &str)> = UiFont::ALL.iter().map(|f| (*f, f.label())).collect();
    choice(ui, t, "Font", "Interface font", &mut s.font, &fonts);
    choice(
        ui,
        t,
        "Interface scale",
        "Make the whole interface larger or smaller",
        &mut s.ui_scale,
        &[
            (80, "80%"),
            (90, "90%"),
            (100, "100%"),
            (110, "110%"),
            (125, "125%"),
            (150, "150%"),
            (175, "175%"),
        ],
    );
    cards(
        ui,
        t,
        &mut s.density,
        &[
            (Density::Compact, "Compact", "More rows on screen"),
            (
                Density::Comfortable,
                "Comfortable",
                "Larger targets and text",
            ),
        ],
    );
    choice(
        ui,
        t,
        "Toolbar icons",
        "Glyph style for commands and the sidebar",
        &mut s.icon_set,
        &[
            (IconSet::Classic, "Classic (MDL2)"),
            (IconSet::Fluent, "Fluent (Windows 11)"),
        ],
    );
    choice(
        ui,
        t,
        "File icons",
        "Simple icons look uniform; thumbnails still show",
        &mut s.file_icons,
        &[
            (FileIcons::System, "Windows icons"),
            (FileIcons::Simple, "Simple"),
        ],
    );
    section(ui, "Panes", t);
    toggle(
        ui,
        t,
        "Details pane",
        "Show metadata and a preview of the selected item on the right (Alt+Shift+P)",
        &mut s.details_pane,
    );
    toggle(
        ui,
        t,
        "Full path in title bar",
        "Show the whole folder path in the window title",
        &mut s.full_path_title,
    );
    toggle(
        ui,
        t,
        "Drive letter before name",
        "Show \"C: Windows\" instead of \"Windows (C:)\" in the sidebar",
        &mut s.drive_letter_first,
    );
    section(ui, "Sidebar", t);
    toggle(
        ui,
        t,
        "Bookmarks",
        "Folders and files you saved with the star (Ctrl+D)",
        &mut s.side_bookmarks,
    );
    toggle(
        ui,
        t,
        "Quick access",
        "Home, Desktop, Documents and the other user folders",
        &mut s.side_quick,
    );
    toggle(
        ui,
        t,
        "Frequent",
        "Folders you open often (stops tracking visits when off)",
        &mut s.frequent_folders,
    );
    toggle(
        ui,
        t,
        "Recent",
        "Folders you opened recently",
        &mut s.side_recent,
    );
    toggle(ui, t, "Tags", "Colour and custom tags", &mut s.side_tags);
    toggle(
        ui,
        t,
        "Cloud",
        "SFTP, FTP, WebDAV, S3, Google Drive, OneDrive, Dropbox",
        &mut s.side_cloud,
    );
    toggle(
        ui,
        t,
        "Workspaces",
        "Saved sets of tabs (shown once you save one)",
        &mut s.side_workspaces,
    );
    toggle(ui, t, "Linux", "WSL distributions", &mut s.side_linux);
}
fn files(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "Visibility", t);
    toggle(
        ui,
        t,
        "Show hidden files and folders",
        "Hidden items appear faded (Ctrl+H)",
        &mut s.show_hidden,
    );
    toggle(
        ui,
        t,
        "Show protected operating system files",
        "Items marked both hidden and system, like desktop.ini",
        &mut s.show_protected,
    );
    toggle(
        ui,
        t,
        "Hide extensions for known file types",
        "Extensions stay visible for unregistered types",
        &mut s.hide_extensions,
    );
    section(ui, "Display", t);
    toggle(
        ui,
        t,
        "Color compressed and encrypted files",
        "NTFS-compressed names in blue, encrypted names in green",
        &mut s.color_compressed,
    );
    toggle(
        ui,
        t,
        "Folder tips",
        "Hovering a folder shows its size and first few items",
        &mut s.folder_tips,
    );
    toggle(
        ui,
        t,
        "Folder sizes",
        "Show the size of folders in the Size column (local drives; worked out in the background)",
        &mut s.folder_sizes,
    );
    toggle(
        ui,
        t,
        "Git status",
        "Mark changed, new and ignored files in Git repositories (needs Git installed)",
        &mut s.git_status,
    );
    toggle(
        ui,
        t,
        "Terminal follows the folder",
        "The terminal panel (Ctrl+`) changes to the folder you browse when it's at a prompt",
        &mut s.terminal_follow,
    );
    toggle(
        ui,
        t,
        "Item check boxes",
        "Select several items with the mouse without holding Ctrl",
        &mut s.checkboxes,
    );
    choice(
        ui,
        t,
        "Size units",
        "How file sizes are written",
        &mut s.size_units,
        &[
            (SizeUnits::Windows, "KB, MB (Windows)"),
            (SizeUnits::Iec, "KiB, MiB (IEC)"),
            (SizeUnits::Decimal, "kB, MB (decimal)"),
        ],
    );
    choice(
        ui,
        t,
        "Dates",
        "How modification times are written",
        &mut s.date_style,
        &[
            (DateStyle::Absolute, "2024-03-14 10:42"),
            (DateStyle::Relative, "Today, 10:42"),
        ],
    );
}

fn views(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "Layout", t);
    let options: Vec<(ViewMode, &str)> = ViewMode::ALL.iter().map(|v| (*v, v.label())).collect();
    choice(
        ui,
        t,
        "Default view",
        "Used for folders you haven't customized",
        &mut s.default_view,
        &options,
    );
    choice(
        ui,
        t,
        "Columns in column view",
        "How many folders column view shows side by side",
        &mut s.column_count,
        &[(2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6")],
    );
    toggle(
        ui,
        t,
        "Remember each folder's view",
        "Keep sort, grouping and layout per folder",
        &mut s.remember_views,
    );
    section(ui, "Sorting", t);
    toggle(
        ui,
        t,
        "Folders first",
        "List folders before files when sorting",
        &mut s.folders_first,
    );
    toggle(
        ui,
        t,
        "Natural number order",
        "Sort \"file2\" before \"file10\"",
        &mut s.natural_sort,
    );
}

fn behavior(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "Opening items", t);
    choice(
        ui,
        t,
        "Click items to",
        "",
        &mut s.click,
        &[
            (ClickMode::Double, "Double-click to open"),
            (ClickMode::Single, "Single-click to open"),
        ],
    );
    choice(
        ui,
        t,
        "Open folders in",
        "Applies to double-click and Enter",
        &mut s.open_folders,
        &[
            (OpenFolders::SameTab, "The same tab"),
            (OpenFolders::NewTab, "A new tab"),
            (OpenFolders::NewWindow, "A new window"),
        ],
    );
    section(ui, "Deleting", t);
    toggle(
        ui,
        t,
        "Use the Recycle Bin",
        "Off: Delete removes items permanently",
        &mut s.use_recycle_bin,
    );
    toggle(
        ui,
        t,
        "Confirm before deleting",
        "Ask before moving items to the Recycle Bin",
        &mut s.confirm_delete,
    );
}

/// Returns true when "Rebuild" was clicked.
fn search(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    content: Option<&crate::content_svc::Shared>,
) -> bool {
    let mut rebuild = false;
    section(ui, "File names", t);
    toggle(
        ui,
        t,
        "Use Windows Search index",
        "Faster contents search in indexed locations",
        &mut s.windows_search,
    );
    toggle(
        ui,
        t,
        "Instant file name index",
        "Index all fixed drives for as-you-type search (Ctrl+Shift+F)",
        &mut s.index_enabled,
    );
    if s.index_enabled {
        toggle(
            ui,
            t,
            "Fast first index (administrator)",
            "Read the NTFS file table once; asks for permission",
            &mut s.index_admin,
        );
    }
    section(ui, "File contents", t);
    toggle(
        ui,
        t,
        "Index document contents",
        "Text, Office, PDF, RTF and HTML files, for content:word searches",
        &mut s.content_index,
    );
    if s.content_index && !s.index_enabled && !filtering() {
        ui.label(
            RichText::new("Needs the instant file name index above.")
                .size(t.small())
                .color(t.warn),
        );
    }
    if let Some(c) = content {
        use crate::content_svc::Phase;
        use std::sync::atomic::Ordering::Relaxed;
        let docs = crate::boxsearch::thousands(c.docs.load(Relaxed) as usize);
        let status = match c.phase() {
            Phase::Starting => "Starting…".to_owned(),
            Phase::Waiting => "Waiting for the file name index…".to_owned(),
            Phase::Indexing => {
                let (d, q) = (c.done.load(Relaxed), c.queued.load(Relaxed));
                format!(
                    "Reading {} of {} files · {docs} documents indexed\n{}",
                    crate::boxsearch::thousands(d),
                    crate::boxsearch::thousands(q),
                    c.current()
                )
            }
            Phase::Ready => format!("{docs} documents indexed; changes are picked up live"),
            Phase::Failed(e) => format!("The content index failed: {e}"),
        };
        row(ui, t, "Content index", &status, |ui| {
            if ui.button("Rebuild").clicked() {
                rebuild = true;
            }
        });
    }
    if s.content_index {
        row(
            ui,
            t,
            "Skip these folders",
            "One per line: a name skips it anywhere; a path (?: = any drive) skips that folder",
            |_| {},
        );
        if filtering() && !shown(ui, t, "skip these folders exclude") {
            return rebuild;
        }
        let mut text = s.content_exclude.join("\n");
        let edit = ui.add(
            egui::TextEdit::multiline(&mut text)
                .desired_rows(6)
                .desired_width(f32::INFINITY)
                .font(egui::TextStyle::Monospace),
        );
        if edit.changed() {
            s.content_exclude = text.split('\n').map(str::to_owned).collect();
        }
        if ui.small_button("Reset to defaults").clicked() {
            s.content_exclude = crate::content_svc::DEFAULT_EXCLUDES
                .iter()
                .map(|x| (*x).to_owned())
                .collect();
        }
    }
    section(ui, "Everything", t);
    let ev = if s.everything_ipc {
        match crate::everything::status(ui.ctx()) {
            Some(i) if i.db_loaded => format!("Connected to Everything {}", i.version),
            Some(i) => format!("Everything {} is loading its database", i.version),
            None => "Everything isn't running; our own indexes are used".to_owned(),
        }
    } else {
        "Searches use only our own indexes".to_owned()
    };
    toggle(
        ui,
        t,
        "Use Everything when it's running",
        &ev,
        &mut s.everything_ipc,
    );
    rebuild
}

fn startup(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "When the app starts", t);
    choice(
        ui,
        t,
        "Open to",
        "Used when no tabs are restored",
        &mut s.startup,
        &[
            (Startup::Home, "Home folder"),
            (Startup::ThisPc, "This PC"),
            (Startup::LastFolder, "Last folder"),
        ],
    );
    toggle(
        ui,
        t,
        "Restore previous tabs",
        "Reopen the tabs and split layout from last time",
        &mut s.restore_tabs,
    );
}

// ---- keyboard shortcuts ---------------------------------------------------------------

/// State of the Keyboard shortcuts page.
#[derive(Default)]
pub(crate) struct ShortcutEdit {
    /// Command waiting for a key press.
    pub capturing: Option<crate::commands::Cmd>,
    /// (command, chord, the command that has it now), waiting for "Move it here".
    pending: Option<(
        crate::commands::Cmd,
        egui::KeyboardShortcut,
        crate::commands::Cmd,
    )>,
    /// Why the last chord was refused, shown under its command.
    message: Option<(crate::commands::Cmd, String)>,
}

fn plugin_shortcuts() -> Vec<(String, egui::KeyboardShortcut)> {
    crate::plugins_ui::shortcuts()
        .into_iter()
        .map(|(r, sc)| (format!("{} › {}", r.plugin, r.action), sc))
        .collect()
}

fn set_keys(s: &mut Settings, cmd: crate::commands::Cmd, keys: &[egui::KeyboardShortcut]) {
    use crate::keymap::{cmd_id, same, to_text};
    let defaults = crate::commands::info(cmd).keys;
    let is_default =
        keys.len() == defaults.len() && keys.iter().zip(defaults).all(|(a, b)| same(a, b));
    if is_default {
        s.shortcuts.remove(&cmd_id(cmd));
    } else {
        s.shortcuts
            .insert(cmd_id(cmd), keys.iter().map(to_text).collect());
    }
}

fn current_keys(s: &Settings, cmd: crate::commands::Cmd) -> Vec<egui::KeyboardShortcut> {
    crate::keymap::Keymap::new(&s.shortcuts).keys(cmd).to_vec()
}

/// Moves `sc` to `cmd`, taking it from whichever command had it.
fn assign(s: &mut Settings, cmd: crate::commands::Cmd, sc: egui::KeyboardShortcut) {
    let km = crate::keymap::Keymap::new(&s.shortcuts);
    if let Some(other) = km.owner(&sc, cmd) {
        let rest: Vec<_> = km
            .keys(other)
            .iter()
            .filter(|k| !crate::keymap::same(k, &sc))
            .copied()
            .collect();
        set_keys(s, other, &rest);
    }
    let mut keys = current_keys(s, cmd);
    if !keys.iter().any(|k| crate::keymap::same(k, &sc)) {
        keys.push(sc);
    }
    set_keys(s, cmd, &keys);
}

/// Records the next key press for the command being edited.
fn capture_shortcut(
    ctx: &egui::Context,
    s: &mut Settings,
    edit: &mut ShortcutEdit,
    plugins: &[(String, egui::KeyboardShortcut)],
) {
    let Some(cmd) = edit.capturing else { return };
    let pressed = ctx.input_mut(|i| {
        let mut found = None;
        i.events.retain(|e| match e {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => {
                if found.is_none() {
                    // With Shift, the logical key may be a symbol ("@" for 2): use the key's
                    // position instead.
                    let key = if modifiers.shift {
                        physical_key.unwrap_or(*key)
                    } else {
                        *key
                    };
                    found = Some((key, *modifiers));
                }
                false
            }
            egui::Event::Key { .. } | egui::Event::Text(_) => false,
            _ => true,
        });
        found
    });
    let Some((key, m)) = pressed else { return };
    edit.capturing = None;
    if key == egui::Key::Escape && !m.ctrl && !m.command && !m.shift && !m.alt {
        return;
    }
    let sc = crate::keymap::chord(m.ctrl || m.command, m.shift, m.alt, key);
    let km = crate::keymap::Keymap::new(&s.shortcuts);
    if km.keys(cmd).iter().any(|k| crate::keymap::same(k, &sc)) {
        return;
    }
    match crate::keymap::check(&km, cmd, &sc, plugins) {
        None => {
            let mut keys = current_keys(s, cmd);
            keys.push(sc);
            set_keys(s, cmd, &keys);
            edit.message = None;
        }
        Some(crate::keymap::Problem::Taken(other)) => {
            edit.pending = Some((cmd, sc, other));
            edit.message = None;
        }
        Some(p) => edit.message = Some((cmd, p.message(&sc))),
    }
}

fn keyboard(ui: &mut Ui, s: &mut Settings, t: &Theme, edit: &mut ShortcutEdit) {
    use crate::keymap::{Keymap, to_text};
    let km = Keymap::new(&s.shortcuts);
    if shown(
        ui,
        t,
        "keyboard shortcuts keys hotkeys change reset conflicts fixed ctrl 1 9 tabs bookmarks",
    ) {
        ui.label(
            RichText::new(
                "Click + to record a new shortcut, or a shortcut to remove it. Keys Windows \
                 reserves (Alt+F4, Alt+Tab, Ctrl+Esc…), keys text boxes need, and fixed keys \
                 are refused: Ctrl+1…9 switch tabs, Ctrl+Alt+1…9 open bookmarks, Alt+Shift+1…9 \
                 open workspaces, and arrows, Enter, Backspace and Esc work the file list.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_space(4.0);
        for (sc, cmds) in km.clashes() {
            let names: Vec<&str> = cmds
                .iter()
                .map(|c| crate::commands::info(*c).label)
                .collect();
            ui.label(
                RichText::new(format!(
                    "{} is set for {}; only the first one works.",
                    to_text(&sc),
                    names.join(" and ")
                ))
                .size(t.small())
                .color(t.warn),
            );
        }
        if !s.shortcuts.is_empty()
            && crate::search_ui::ghost_button(
                ui,
                t,
                Some(glyph::REFRESH),
                "Reset all shortcuts",
                false,
            )
            .clicked()
        {
            s.shortcuts.clear();
            *edit = ShortcutEdit::default();
        }
    }
    section(ui, "Commands", t);
    for (info, keys) in km.iter() {
        let cmd = info.cmd;
        let texts: Vec<String> = keys.iter().map(to_text).collect();
        if !shown(
            ui,
            t,
            &format!("{} {} shortcut", info.label, texts.join(" ")),
        ) {
            continue;
        }
        let changed = s.shortcuts.contains_key(&crate::keymap::cmd_id(cmd));
        let frame = egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 6));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(info.label).color(t.text));
                if changed {
                    ui.label(RichText::new("changed").size(t.small()).color(t.accent));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if changed
                        && theme::icon_button(ui, glyph::REFRESH, true)
                            .on_hover_text("Back to the default")
                            .clicked()
                    {
                        s.shortcuts.remove(&crate::keymap::cmd_id(cmd));
                        edit.message = None;
                    }
                    if edit.capturing == Some(cmd) {
                        ui.label(
                            RichText::new("Press a shortcut… (Esc cancels)")
                                .size(t.small())
                                .color(t.accent),
                        );
                    } else if ui
                        .add(Button::new("+").min_size(Vec2::new(26.0, 22.0)))
                        .on_hover_text("Add a shortcut")
                        .clicked()
                    {
                        edit.capturing = Some(cmd);
                        edit.pending = None;
                        edit.message = None;
                    }
                    for (i, text) in texts.iter().enumerate().rev() {
                        if ui
                            .add(Button::new(RichText::new(text).size(t.small() + 1.0)))
                            .on_hover_text("Click to remove")
                            .clicked()
                        {
                            let mut rest = keys.to_vec();
                            rest.remove(i);
                            set_keys(s, cmd, &rest);
                        }
                    }
                });
            });
            if let Some((c, msg)) = &edit.message
                && *c == cmd
            {
                ui.label(RichText::new(msg).size(t.small()).color(t.danger));
            }
            if let Some((c, sc, other)) = edit.pending
                && c == cmd
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(crate::keymap::Problem::Taken(other).message(&sc))
                            .size(t.small())
                            .color(t.warn),
                    );
                    if ui.button("Move it here").clicked() {
                        assign(s, cmd, sc);
                        edit.pending = None;
                    }
                    if ui.button("Cancel").clicked() {
                        edit.pending = None;
                    }
                });
            }
        });
    }
}
