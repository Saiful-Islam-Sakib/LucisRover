//! Custom window chrome: the tab strip doubles as the title bar (design/ui-mockup.html), so the
//! native caption is turned off and this draws the minimize/maximize/close buttons, lets the empty
//! strip move the window, and resizes from the window edges.
#![forbid(unsafe_code)]

use crate::ui::widgets::ButtonRole;
use eframe::egui::{
    self, Color32, CursorIcon, Pos2, Rect, ResizeDirection, Sense, Ui, Vec2, ViewportCommand,
};

use crate::theme::{self, Theme};

const MINIMIZE: char = '\u{E921}';
const MAXIMIZE: char = '\u{E922}';
const RESTORE: char = '\u{E923}';
const CLOSE: char = '\u{E8BB}';

/// Width of each caption button.
pub const BUTTON_W: f32 = 46.0;
/// Space the caption buttons take at the right of the tab strip.
pub const BUTTONS_W: f32 = BUTTON_W * 3.0;
/// How close to the window edge the pointer must be to resize.
const EDGE: f32 = 5.0;

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Makes the empty parts of `rect` act like a title bar: drag to move, double-click to maximize,
/// right-click for the window menu. Call before drawing the tabs so they take priority.
pub fn title_area(ui: &mut Ui, rect: Rect) {
    let resp = ui.interact(
        rect,
        ui.scope_id().with("title-drag"),
        Sense::click_and_drag(),
    );
    let ctx = ui.ctx();
    if resp.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(ctx)));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Draws minimize / maximize / close at the right of `strip`.
pub fn caption_buttons(ui: &mut Ui, strip: Rect) {
    let t = Theme::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let max = maximized(&ctx);
    let buttons = [
        (MINIMIZE, "Minimize"),
        (
            if max { RESTORE } else { MAXIMIZE },
            if max { "Restore" } else { "Maximize" },
        ),
        (CLOSE, "Close"),
    ];
    for (i, (g, tip)) in buttons.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            Pos2::new(strip.right() - BUTTONS_W + i as f32 * BUTTON_W, strip.top()),
            Vec2::new(BUTTON_W, strip.height()),
        );
        let resp = ui
            .interact(rect, ui.scope_id().with(("caption", i)), Sense::click())
            .on_hover_text(tip)
            .button_role(tip);
        let close = i == 2;
        let (fill, fg) = if close && resp.hovered() {
            let red = if resp.is_pointer_button_down_on() {
                Color32::from_rgb(0x94, 0x1F, 0x14)
            } else {
                Color32::from_rgb(0xC4, 0x2B, 0x1C)
            };
            (red, Color32::WHITE)
        } else if resp.is_pointer_button_down_on() {
            (t.pressed, t.text)
        } else if resp.hovered() {
            (t.hover, t.text)
        } else {
            (Color32::TRANSPARENT, t.text)
        };
        let ne = if close && !max { 8 } else { 0 };
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                ne,
                ..Default::default()
            },
            fill,
        );
        theme::paint_glyph(ui, rect.center(), g, 10.0, fg);
        if resp.clicked() {
            ctx.send_viewport_cmd(match i {
                0 => ViewportCommand::Minimized(true),
                1 => ViewportCommand::Maximized(!max),
                _ => ViewportCommand::Close,
            });
        }
    }
}

/// Resizes the window when the pointer is pressed on one of its edges. Call early in the frame,
/// before widgets near the edge see the press.
pub fn edge_resize(ctx: &egui::Context) {
    if maximized(ctx) || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let screen = ctx.content_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let (l, r) = (p.x - screen.left() < EDGE, screen.right() - p.x < EDGE);
    let (t, b) = (p.y - screen.top() < EDGE, screen.bottom() - p.y < EDGE);
    let dir = match (l, r, t, b) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (.., true) => ResizeDirection::South,
        _ => return,
    };
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

/// Applies a Windows 11 backdrop material and the dark/light frame mode. Returns whether the
/// material is active (needs Windows 11 22H2; older systems reject the attribute).
pub fn apply_backdrop(
    hwnd: windows::Win32::Foundation::HWND,
    backdrop: crate::settings::Backdrop,
    dark: bool,
) -> bool {
    use crate::settings::Backdrop;
    use lucis_rover_platform::appearance::{self, Backdrop as NativeBackdrop};
    let backdrop = match backdrop {
        Backdrop::None => NativeBackdrop::None,
        Backdrop::Mica => NativeBackdrop::Mica,
        Backdrop::MicaAlt => NativeBackdrop::MicaAlt,
        Backdrop::Acrylic => NativeBackdrop::Acrylic,
    };
    appearance::apply_backdrop(hwnd, backdrop, dark)
}

/// Native touches for the captionless window: Windows 11 rounded corners and the drop shadow
/// (a 1 px frame extended into the client area brings the DWM shadow back).
pub fn style_window(hwnd: windows::Win32::Foundation::HWND) {
    lucis_rover_platform::appearance::style_window(hwnd)
}
