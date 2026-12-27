//! Tool windows in their own OS windows.

use crate::theme::Theme;
use eframe::egui::{self, Context, Pos2, Ui, ViewportBuilder, ViewportClass, ViewportCommand};

/// Shows `add` in its own OS window, so it moves, resizes and never covers the file list.
/// `first_at` places it the first time (screen points); otherwise it opens centred over the
/// app window. It keeps its place while the app runs. Returns `false` once the user closes it
/// with its title-bar button or Escape. Where the backend can't open more windows (tests), egui
/// shows it as a window inside the app instead.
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
    let at_id = egui::Id::unique((key, "tool-window-at"));
    let at = match ctx.data(|d| d.get_temp::<Pos2>(at_id)) {
        Some(at) => at,
        None => {
            let at = first_at.unwrap_or_else(|| {
                let app = ctx
                    .input(|i| i.viewport().outer_rect)
                    .unwrap_or(egui::Rect::ZERO);
                (app.center() - egui::vec2(size[0], size[1]) / 2.0).max(app.min)
            });
            ctx.data_mut(|d| d.insert_temp(at_id, at));
            at
        }
    };
    let builder = ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(min)
        .with_position(at);
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(key), builder, |ui, class| {
        let ctx = ui.ctx().clone();
        if class != ViewportClass::EmbeddedWindow && ctx.cumulative_pass_nr() == 0 {
            // The title bar follows the app's theme, not the system's.
            ctx.send_viewport_cmd(ViewportCommand::SetTheme(if t.dark {
                egui::SystemTheme::Dark
            } else {
                egui::SystemTheme::Light
            }));
        }
        egui::Frame::new()
            .fill(t.glass_fill().to_opaque())
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                add(ui);
            });
        let typing = ctx.egui_wants_keyboard_input();
        !ctx.input(|i| {
            i.viewport().close_requested() || (!typing && i.key_pressed(egui::Key::Escape))
        })
    })
}
