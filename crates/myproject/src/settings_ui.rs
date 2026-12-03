//! The Settings window: appearance, Folder Options-style toggles and startup behavior. Every
//! change applies immediately and is saved with the session.

use eframe::egui::{
    self, Align, Button, Color32, FontId, Layout, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use myproject_core::format::{DateStyle, SizeUnits};

use crate::{
    app::App,
    fonts,
    settings::{ClickMode, Density, OpenFolders, Settings, Startup, ThemeChoice, ViewMode},
    theme::{self, Theme, glyph},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Appearance,
    Files,
    Views,
    Behavior,
    Startup,
}

impl Page {
    const ALL: [Page; 5] = [
        Page::Appearance,
        Page::Files,
        Page::Views,
        Page::Behavior,
        Page::Startup,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Files => "Files and folders",
            Page::Views => "Views and sorting",
            Page::Behavior => "Behavior",
            Page::Startup => "Startup",
        }
    }

    fn glyph(self) -> char {
        match self {
            Page::Appearance => glyph::VIEW,
            Page::Files => glyph::FOLDER,
            Page::Views => glyph::SORT,
            Page::Behavior => glyph::OPEN,
            Page::Startup => glyph::HOME,
        }
    }
}

impl App {
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let t = Theme::get(ctx);
        let page_id = egui::Id::unique("settings-page");
        let mut page: Page = ctx.data(|d| d.get_temp(page_id)).unwrap_or_default();
        let mut open = true;
        let before = self.settings.clone();
        let screen = ctx.content_rect();
        let size = Vec2::new(
            760.0_f32.min(screen.width() - 40.0),
            560.0_f32.min(screen.height() - 40.0),
        );
        egui::Window::new("Settings")
            .id(egui::Id::unique("settings-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::window(&ctx.global_style())
                    .fill(t.surface)
                    .inner_margin(0)
                    .corner_radius(10),
            )
            .title_bar(false)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                let full = ui.max_rect();
                let nav = egui::Rect::from_min_size(full.min, Vec2::new(200.0, size.y));
                ui.painter().rect_filled(
                    nav,
                    egui::CornerRadius {
                        nw: 10,
                        sw: 10,
                        ne: 0,
                        se: 0,
                    },
                    t.chrome,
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
                c.add_space(14.0);
                for p in Page::ALL {
                    if theme::side_item(&mut c, p.glyph(), p.label(), page == p, None).clicked() {
                        page = p;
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
                    RichText::new(page.label())
                        .font(FontId::new(20.0, fonts::semibold()))
                        .color(t.text),
                );
                c.add_space(12.0);
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut c, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let s = &mut self.settings;
                        match page {
                            Page::Appearance => appearance(ui, s, &t),
                            Page::Files => files(ui, s, &t),
                            Page::Views => views(ui, s, &t),
                            Page::Behavior => behavior(ui, s, &t),
                            Page::Startup => startup(ui, s, &t),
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
            });
        ctx.data_mut(|d| d.insert_temp(page_id, page));
        if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.settings_open = false;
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

// ---- building blocks ------------------------------------------------------------------

fn section(ui: &mut Ui, title: &str, t: &Theme) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(t.small()).color(t.muted).strong());
    ui.add_space(2.0);
}

/// One setting row: title and description on the left, a control on the right.
fn row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::new()
        .fill(t.canvas)
        .corner_radius(8)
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
                t.canvas
            };
            let stroke = if sel {
                Stroke::new(1.5, t.accent)
            } else {
                Stroke::new(1.0, t.line)
            };
            ui.painter()
                .rect(rect, 8, fill, stroke, egui::StrokeKind::Inside);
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

// ---- pages ----------------------------------------------------------------------------

fn appearance(ui: &mut Ui, s: &mut Settings, t: &Theme) {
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
    section(ui, "Density", t);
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
    section(ui, "Search and history", t);
    toggle(
        ui,
        t,
        "Frequent folders",
        "Track often-used folders for the sidebar",
        &mut s.frequent_folders,
    );
    toggle(
        ui,
        t,
        "Use Windows Search index",
        "Faster search in indexed locations",
        &mut s.windows_search,
    );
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
