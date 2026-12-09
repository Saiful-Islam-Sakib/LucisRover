//! Catches Ctrl+C / Ctrl+X / Ctrl+V / Shift+Delete before egui-winit turns them into clipboard
//! events. egui-winit swallows the key presses, drops Ctrl+V entirely when the clipboard holds
//! files instead of text, and reports Shift+Delete as "cut". A window subclass records the real
//! keys, and [`inject`] replays them as ordinary key events while no text field has focus.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Event, Key, Modifiers, RawInput};
use lucis_rover_platform::window_input::{self as native, WindowInput};
pub use lucis_rover_platform::window_input::{main_window, shift_held, take_device_change};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
static RELEASE: AtomicBool = AtomicBool::new(false);

pub fn install(window: &impl HasWindowHandle, ctx: &egui::Context) -> Result<WindowInput, String> {
    let handle = window.window_handle().map_err(|error| {
        format!("Couldn't access the main window for shortcut capture: {error}")
    })?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return Err("Shortcut capture requires a Windows window.".into());
    };
    let input = WindowInput::install(h.hwnd.get(), crate::ui::repaint::wake(ctx))
        .map_err(|error| format!("Couldn't enable native file shortcuts: {error}"))?;
    crate::chrome::style_window(native::main_window());
    Ok(input)
}

/// OLE drag and drop swallows the mouse-up that ends it; this makes the next frame see one.
pub fn release_pointer(ctx: &egui::Context) {
    RELEASE.store(true, Ordering::Relaxed);
    ctx.request_repaint();
}

/// Adds the recorded keys to this frame's input. Text fields keep egui's own clipboard events.
pub fn inject(ctx: &egui::Context, raw: &mut RawInput) {
    if RELEASE.swap(false, Ordering::Relaxed) && ctx.input(|i| i.pointer.primary_down()) {
        let pos = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default();
        raw.events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        raw.events.push(Event::PointerGone);
    }
    let pending = native::take_keys();
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
    for (pressed, key, modifiers) in [
        (pending.copy, Key::C, ctrl),
        (pending.cut, Key::X, ctrl),
        (pending.paste, Key::V, ctrl),
        (pending.shift_delete, Key::Delete, Modifiers::SHIFT),
    ] {
        if pressed {
            // Drop egui-winit's translation so nothing else reacts twice.
            raw.events
                .retain(|e| !matches!(e, Event::Copy | Event::Cut | Event::Paste(_)));
            raw.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
    }
}
