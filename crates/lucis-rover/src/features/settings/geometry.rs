//! Settings geometry.

use crate::theme::Theme;
use eframe::egui::{self, Sense, Stroke, Ui, Vec2};

// ---- window geometry ------------------------------------------------------------------

pub(in crate::features::settings) const MIN_SIZE: Vec2 = Vec2::new(620.0, 420.0);

pub(in crate::features::settings) fn default_rect(screen: egui::Rect) -> egui::Rect {
    let size = Vec2::new(760.0, 560.0).min(screen.size() - Vec2::splat(40.0));
    egui::Rect::from_center_size(screen.center(), size.max(Vec2::splat(200.0)))
}

/// Keeps the window at least the minimum size, no larger than the app, and on screen.
pub(in crate::features::settings) fn clamp_rect(r: egui::Rect, screen: egui::Rect) -> egui::Rect {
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
pub(in crate::features::settings) fn resize_grips(
    ui: &mut Ui,
    full: egui::Rect,
    mut win: egui::Rect,
    t: &Theme,
) -> egui::Rect {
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
