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
    pub(super) shells: Option<Vec<crate::services::terminal::Shell>>,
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
    pub(super) open_logs: bool,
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
    let mut open_logs = false;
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
    // With Liquid Glass the sheet paints its own backing and border (see below).
    let window_stroke = ctx.global_style().visuals.window_stroke;
    egui::Window::new("Settings")
        .id(egui::Id::unique("settings-window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .fixed_pos(win.min)
        .fixed_size(size)
        .frame(
            egui::Frame::window(&ctx.global_style())
                .fill(if t.liquid.is_some() {
                    Color32::TRANSPARENT
                } else {
                    t.surface
                })
                .stroke(if t.liquid.is_some() {
                    Stroke::NONE
                } else {
                    window_stroke
                })
                .inner_margin(0)
                .corner_radius(radius),
        )
        .title_bar(false)
        .show(ctx, |ui| {
            ui.set_min_size(size);
            let full = ui.max_rect();
            if t.liquid.is_some() {
                // Glass over the wallpaper, not over the file list: its text would show
                // through the translucent fill and compete with the settings text.
                theme::paint_glass_sheet(ui.painter(), screen, full, f32::from(radius), &t);
                ui.painter()
                    .rect_stroke(full, radius, window_stroke, egui::StrokeKind::Inside);
            }
            // Drag the header to move; double-click it to maximize or restore.
            let head = egui::Rect::from_min_size(
                full.min,
                Vec2::new((full.width() - 48.0).max(0.0), 46.0),
            );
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
            let footer = egui::Rect::from_min_max(
                egui::pos2(nav.left() + 10.0, nav.bottom() - 54.0),
                nav.max - Vec2::new(10.0, 12.0),
            );
            ScrollArea::vertical()
                .id_salt("settings-navigation")
                .max_height((footer.top() - c.cursor().top() - 12.0).max(0.0))
                .show(&mut c, |ui| {
                    for p in Page::ALL {
                        if theme::side_item(ui, p.glyph(), p.label(), page == p && !searching, None)
                            .clicked()
                        {
                            page = p;
                            query.clear();
                        }
                    }
                });
            let mut footer_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(footer)
                    .layout(Layout::top_down(Align::Min)),
            );
            footer_ui.separator();
            footer_ui.add_space(6.0);
            {
                let ui = &mut footer_ui;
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
            }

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
                            Page::Files => files(ui, s, &t, env.components, env.shells.as_deref()),
                            Page::Views => views(ui, s, &t),
                            Page::Behavior => open_logs |= behavior(ui, s, &t),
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
            if theme::icon_button_sized(&mut cc, glyph::CLOSE, true, 30.0, 16.0)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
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
    // Leaving the Keyboard page ends a shortcut recording; otherwise every key, global shortcuts
    // included, keeps going to it from another page.
    if ctx
        .data(|d| d.get_temp::<Page>(page_id))
        .is_some_and(|before| before != page)
    {
        shortcuts.capturing = None;
    }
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
        open_logs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_settings_keeps_reset_visible_and_close_uses_a_button_cursor() {
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        let mut shortcuts = ShortcutEdit::default();
        let plugins = crate::features::plugins::state::PluginState::default();
        let components = crate::tools::State::default();
        let everything = crate::tools::EverythingStatus::default();
        let updater = crate::update::Updater::new(&crate::services::tasks::Wake::new(|_| {}));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 400.0));
        for frame in 0..4 {
            let win = ctx
                .data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("settings-rect")))
                .unwrap_or_else(|| clamp_rect(default_rect(screen), screen));
            let pointer = egui::pos2(win.right() - 24.0, win.top() + 24.0);
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(pointer)],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |_| {
                show(
                    &ctx,
                    &mut settings,
                    &mut shortcuts,
                    Env {
                        plugins: &plugins,
                        components: &components,
                        shells: None,
                        everything: &everything,
                        wsl_ready: false,
                        wsl_status: "Not installed".into(),
                        updater: &updater,
                        content: None,
                        backdrop_active: false,
                        windows_version: &Ok("Test".into()),
                        build_id: None,
                        architecture: "x64",
                    },
                );
            });
            if frame == 3 {
                assert_eq!(
                    output.platform_output.cursor_icon,
                    egui::CursorIcon::PointingHand
                );
                let reset = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Text(text)
                            if text.galley.job.text == "Restore defaults" =>
                        {
                            Some(text.galley.rect.translate(text.pos.to_vec2()))
                        }
                        _ => None,
                    })
                    .expect("reset button must remain visible");
                assert!(screen.shrink(8.0).contains_rect(reset), "{reset:?}");
            }
            output.textures_delta.clear();
        }
    }
}
