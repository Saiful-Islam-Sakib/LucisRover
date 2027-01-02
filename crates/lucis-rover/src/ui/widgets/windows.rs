//! Tool windows in their own OS windows, drawn with the app's own title bar.

use std::collections::BTreeMap;

use crate::theme::{self, Theme};
use eframe::egui::{self, Context, Pos2, Rect, Ui, Vec2, ViewportBuilder, ViewportClass};

/// A dialog: centred over a darkened window, on an opaque `chrome` fill (the glass window fill
/// matches the panels behind it) with room around its content.
pub(crate) fn modal(ctx: &Context, id: egui::Id) -> egui::Modal {
    let t = Theme::get(ctx);
    let frame = egui::Frame::popup(&ctx.global_style())
        .fill(t.chrome)
        .inner_margin(egui::Margin::same(20));
    egui::Modal::new(id)
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(if t.dark {
            150
        } else {
            90
        }))
}

/// Height of a tool window's title bar.
const TITLE_H: f32 = 36.0;

/// Where each tool window was last: left, top (outer, screen points), width, height (inner).
pub(crate) type Placements = BTreeMap<String, [f32; 4]>;

fn places_id() -> egui::Id {
    egui::Id::unique("tool-window-placements")
}

/// The placements to save with the session.
pub(crate) fn placements(ctx: &Context) -> Placements {
    ctx.data(|d| d.get_temp::<Placements>(places_id()))
        .unwrap_or_default()
}

/// Restores placements saved by an earlier run.
pub(crate) fn restore_placements(ctx: &Context, places: Placements) {
    ctx.data_mut(|d| d.insert_temp(places_id(), places));
}

/// A saved placement, if it still lands on a connected monitor.
fn saved(ctx: &Context, key: &str) -> Option<[f32; 4]> {
    let p = *placements(ctx).get(key)?;
    on_screen(ctx, p).then_some(p)
}

/// Whether a saved placement (left, top, width, height in points) still has its title bar on
/// a connected monitor.
pub(crate) fn on_screen(ctx: &Context, p: [f32; 4]) -> bool {
    let ppp = ctx
        .input(|i| i.viewport().native_pixels_per_point)
        .unwrap_or(1.0);
    let px = |v: f32| (v * ppp).round() as i32;
    lucis_rover_platform::appearance::on_a_monitor(
        px(p[0]),
        px(p[1]),
        px(p[0] + p[2]),
        px(p[1] + TITLE_H),
    )
}

/// Shows `add` in its own OS window, so it moves, resizes and never covers the file list. It
/// has the app's title bar, background and window buttons, and opens where it was last left
/// (across runs), else at `first_at` (screen points), else centred over the app window.
/// Returns `false` once the user closes it with its close button or Escape. Where the backend
/// can't open more windows (tests), egui shows it as a window inside the app instead.
pub(crate) fn tool_window(
    ctx: &Context,
    key: &str,
    title: &str,
    size: [f32; 2],
    min: [f32; 2],
    first_at: Option<Pos2>,
    mut add: impl FnMut(&mut Ui),
) -> bool {
    let t = Theme::get(ctx);
    let (at, size) = match saved(ctx, key) {
        Some([x, y, w, h]) => (Pos2::new(x, y), [w.max(min[0]), h.max(min[1])]),
        None => {
            let at = first_at.unwrap_or_else(|| {
                let app = ctx.input(|i| i.viewport().outer_rect).unwrap_or(Rect::ZERO);
                (app.center() - egui::vec2(size[0], size[1]) / 2.0).max(app.min)
            });
            (at, size)
        }
    };
    let styled_id = egui::Id::unique((key, "tool-window-styled"));
    let builder = ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_inner_size(size)
        .with_min_inner_size(min)
        .with_position(at);
    let open =
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(key), builder, |ui, class| {
            let ctx = ui.ctx().clone();
            let own = class != ViewportClass::EmbeddedWindow;
            if own {
                crate::chrome::edge_resize(&ctx);
                if !ctx.data(|d| d.get_temp::<bool>(styled_id).unwrap_or(false))
                    && lucis_rover_platform::appearance::style_window_titled(title)
                {
                    ctx.data_mut(|d| d.insert_temp(styled_id, true));
                }
                let place = ctx.input(|i| {
                    let v = i.viewport();
                    Some((v.outer_rect?, v.inner_rect?))
                });
                if let Some((outer, inner)) = place {
                    let mut places = placements(&ctx);
                    let now = [outer.min.x, outer.min.y, inner.width(), inner.height()];
                    if places.get(key) != Some(&now)
                        && !ctx.input(|i| i.viewport().minimized.unwrap_or(false))
                    {
                        places.insert(key.to_owned(), now);
                        restore_placements(&ctx, places);
                    }
                }
            }
            // The main window's look: the title bar on the wallpaper and the content on the same
            // translucent glass panel as its panes, or a solid fill in the classic look.
            // Shown inside the main window (tests, screenshots), the wallpaper would cover it.
            if own {
                crate::theme::paint_wallpaper(&ctx, &t);
            }
            let glass = own && t.liquid.is_some();
            let fill = if glass {
                egui::Color32::TRANSPARENT
            } else {
                t.glass_fill().to_opaque()
            };
            egui::Frame::new().fill(fill).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if own {
                    title_bar(ui, &t, title);
                } else {
                    // egui's own window has no title bar here (no decorations).
                    ui.label(egui::RichText::new(title).size(t.label()).strong());
                    ui.add_space(theme::space::S);
                }
                let gap = if glass { 8.0 } else { 0.0 };
                let sheet = ui.available_rect_before_wrap();
                let sheet = Rect::from_min_max(
                    sheet.min + egui::vec2(gap, 0.0),
                    sheet.max - egui::vec2(gap, gap),
                );
                if glass {
                    theme::glass_panel(ui.painter(), sheet, t.card_radius(), &t, 1.0);
                }
                ui.scope_builder(egui::UiBuilder::new().max_rect(sheet.shrink(12.0)), |ui| {
                    // Nothing draws past the panel, even content wider than the window.
                    ui.set_clip_rect(sheet.intersect(ui.clip_rect()));
                    ui.set_min_size(ui.available_size());
                    add(ui);
                });
            });
            let typing = ctx.egui_wants_keyboard_input();
            !ctx.input(|i| {
                i.viewport().close_requested() || (!typing && i.key_pressed(egui::Key::Escape))
            })
        });
    if !open {
        // A reopened window is a new native window that needs styling again.
        ctx.data_mut(|d| d.remove::<bool>(styled_id));
    }
    open
}

/// The app's title bar: the app icon and title, drag to move, and the window buttons.
fn title_bar(ui: &mut Ui, t: &Theme, title: &str) {
    let (strip, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), TITLE_H),
        egui::Sense::hover(),
    );
    crate::chrome::title_area(ui, strip);
    theme::paint_glyph(
        ui,
        Pos2::new(strip.left() + 20.0, strip.center().y),
        theme::glyph::FOLDER_FILL,
        14.0,
        t.accent,
    );
    let text = theme::galley(
        ui,
        title,
        egui::FontId::proportional(t.label()),
        t.text,
        strip.width() - crate::chrome::BUTTONS_W - 48.0,
    );
    ui.painter().galley(
        Pos2::new(strip.left() + 36.0, strip.center().y - text.size().y / 2.0),
        text,
        t.text,
    );
    crate::chrome::caption_buttons(ui, strip);
    ui.painter().hline(
        strip.x_range(),
        strip.bottom() - 0.5,
        egui::Stroke::new(1.0, t.line),
    );
}
