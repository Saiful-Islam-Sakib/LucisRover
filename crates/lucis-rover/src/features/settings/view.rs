//! The Settings window: appearance, Folder Options-style toggles and startup behavior. Every
//! change applies immediately and is saved with the session.

use crate::fonts;
use crate::settings::Settings;
use crate::theme::{self, Theme, glyph};
use eframe::egui::{
    self, Align, Button, Color32, FontId, Layout, RichText, ScrollArea, Sense, Stroke, Vec2,
};

use super::state::*;

use super::navigation::*;

use super::geometry::*;

use super::pages::appearance::*;

use super::pages::files::*;

use super::pages::views::*;

use super::pages::behavior::*;

pub(crate) use super::pages::keyboard::ShortcutEdit;
use super::pages::keyboard::*;

use super::pages::search::*;

use super::pages::startup::*;

use super::pages::plugins::*;

use super::pages::components::*;

use super::pages::about::{self, Outcome as AboutAction};
use super::pages::updates::*;

pub(super) struct Env<'a> {
    pub(super) plugins: &'a crate::features::plugins::state::PluginState,
    pub(super) components: &'a crate::tools::State,
    pub(super) everything: &'a crate::tools::EverythingStatus,
    pub(super) wsl_ready: bool,
    pub(super) wsl_status: String,
    pub(super) updater: &'a crate::update::Updater,
    pub(super) content: Option<&'a crate::content_svc::Shared>,
    pub(super) backdrop_active: bool,
    pub(super) windows_version: &'a Result<String, String>,
    pub(super) build_id: Option<&'a str>,
    pub(super) architecture: &'static str,
}

pub(super) struct Outcome {
    pub(super) open: bool,
    pub(super) before: Settings,
    pub(super) plugin: Option<crate::features::plugins::state::PageAction>,
    pub(super) update: Option<UpdateAction>,
    pub(super) component: Option<crate::tools::Action>,
    pub(super) check_everything: bool,
    pub(super) rebuild_content: bool,
    pub(super) about_copy: Option<String>,
    pub(super) about_page: bool,
}

pub(super) fn show(
    ctx: &egui::Context,
    settings: &mut Settings,
    shortcuts: &mut ShortcutEdit,
    env: Env<'_>,
) -> Outcome {
    let mut visible = true;
    let mut rebuild_content = false;
    let t = Theme::get(ctx);
    let page_id = egui::Id::unique("settings-page");
    let query_id = egui::Id::unique("settings-query");
    let rect_id = egui::Id::unique("settings-rect");
    let about_preview_id = egui::Id::unique("settings-about-preview");
    let initial_page = if crate::snapshot::about_scene_requested() {
        Page::About
    } else {
        Page::default()
    };
    let mut page: Page = ctx.data(|d| d.get_temp(page_id)).unwrap_or(initial_page);
    let mut query: String = ctx.data(|d| d.get_temp(query_id)).unwrap_or_default();
    let mut about_preview: bool = ctx
        .data(|d| d.get_temp(about_preview_id))
        .unwrap_or_default();
    let mut open = true;
    let plugin_keys = plugin_shortcuts(&env.plugins.active);
    // While a shortcut is being recorded, every key goes to it (Esc cancels).
    capture_shortcut(ctx, &mut *settings, &mut *shortcuts, &plugin_keys);
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let had_query = !query.is_empty();
    let before = settings.clone();
    let mut plugin_action = None;
    let mut update_action = None;
    let mut component_action = None;
    let mut about_copy = None;
    let mut check_everything = false;
    let backdrop_active = env.backdrop_active;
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
            let mut c =
                ui.new_child(egui::UiBuilder::new().max_rect(nav.shrink2(Vec2::new(10.0, 16.0))));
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
                    let columns = settings.columns;
                    *settings = Settings {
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
            let mut c =
                ui.new_child(egui::UiBuilder::new().max_rect(body.shrink2(Vec2::new(28.0, 20.0))));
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

                    let pages: Vec<Page> = if searching {
                        Page::ALL.to_vec()
                    } else {
                        vec![page]
                    };
                    filter_begin(if searching { &query } else { "" });
                    for p in pages {
                        filter_page(p.label());
                        let s = &mut *settings;
                        match p {
                            Page::Appearance => appearance(
                                ui,
                                s,
                                &t,
                                backdrop_active,
                                env.components,
                                env.wsl_ready,
                                &env.wsl_status,
                            ),
                            Page::Files => files(ui, s, &t, env.components),
                            Page::Views => views(ui, s, &t),
                            Page::Behavior => behavior(ui, s, &t),
                            Page::Keyboard => keyboard(ui, s, &t, &mut *shortcuts),
                            Page::Search => {
                                let outcome =
                                    search(ui, s, &t, env.content, env.everything, env.components);
                                check_everything |= outcome.check_everything;
                                if outcome.rebuild {
                                    rebuild_content = true;
                                }
                            }
                            Page::Startup => startup(ui, s, &t),
                            Page::Plugins => {
                                if let Some(a) = plugins_page(ui, s, &t, env.plugins) {
                                    plugin_action = Some(a);
                                }
                            }
                            Page::Components => {
                                if let Some(action) =
                                    components_page(ui, &t, env.components, &env.wsl_status)
                                {
                                    component_action = Some(action);
                                }
                            }
                            Page::Updates => {
                                if let Some(a) = updates_page(ui, s, &t, env.updater) {
                                    update_action = Some(a);
                                }
                            }
                            Page::About => {
                                if let Some(action) = about::page(
                                    ui,
                                    &t,
                                    env.components,
                                    env.windows_version,
                                    env.build_id,
                                    env.architecture,
                                    &mut about_preview,
                                ) {
                                    match action {
                                        AboutAction::Refresh => {
                                            component_action = Some(crate::tools::Action::Detect);
                                        }
                                        AboutAction::Copy(text) => about_copy = Some(text),
                                    }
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
                visible = false;
            }
            win = resize_grips(ui, full, win, &t);
        });
    ctx.data_mut(|d| {
        d.insert_temp(rect_id, win);
        d.insert_temp(query_id, query.clone());
    });
    ctx.data_mut(|d| d.insert_temp(page_id, page));
    ctx.data_mut(|d| d.insert_temp(about_preview_id, about_preview));
    if esc && had_query {
        ctx.data_mut(|d| d.insert_temp(query_id, String::new()));
    } else if !open || esc {
        visible = false;
        ctx.data_mut(|d| d.remove_temp::<String>(query_id));
    }

    Outcome {
        open: visible,
        before,
        plugin: plugin_action,
        update: update_action,
        component: component_action,
        check_everything,
        rebuild_content,
        about_copy,
        about_page: page == Page::About && query.trim().is_empty(),
    }
}
