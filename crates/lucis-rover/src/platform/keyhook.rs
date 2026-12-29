//! Catches Ctrl+C / Ctrl+X / Ctrl+V / Shift+Delete before egui-winit turns them into clipboard
//! events. egui-winit swallows the key presses, drops Ctrl+V entirely when the clipboard holds
//! files instead of text, and reports Shift+Delete as "cut". A window subclass records the real
//! keys, and [`inject`] replays them as ordinary key events while no text field has focus.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use eframe::egui::{self, Event, Key, Modifiers, RawInput};
use lucis_rover_platform::window_input::{self as native, WindowInput};
pub use lucis_rover_platform::window_input::{main_window, shift_held, take_device_change};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
static RELEASE: AtomicBool = AtomicBool::new(false);
/// The file-manager window being drawn now; 0 means the main window.
static CURRENT: AtomicIsize = AtomicIsize::new(0);

/// The window this frame's UI belongs to: owner for shell dialogs and drags.
pub fn current_window() -> windows::Win32::Foundation::HWND {
    match CURRENT.load(Ordering::Relaxed) {
        0 => main_window(),
        hwnd => windows::Win32::Foundation::HWND(hwnd as *mut _),
    }
}

/// Set while a second window draws (`None` for the main window).
pub fn set_current_window(hwnd: Option<windows::Win32::Foundation::HWND>) {
    CURRENT.store(hwnd.map_or(0, |h| h.0 as isize), Ordering::Relaxed);
}

/// File shortcuts for a second window; they reach that window while it has focus.
pub fn install_secondary(
    hwnd: windows::Win32::Foundation::HWND,
    ctx: &egui::Context,
) -> Result<WindowInput, String> {
    WindowInput::install_secondary(hwnd.0 as isize, crate::ui::repaint::wake(ctx))
        .map_err(|error| format!("Couldn't enable file shortcuts in the new window: {error}"))
}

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
    // Keys pressed in another window go to that window's pass (see `inject_keys`).
    inject_keys(
        main_window(),
        ctx.egui_wants_keyboard_input(),
        &mut raw.events,
    );
}

/// Drops shortcuts no window took (its window closed meanwhile), so they can't fire later.
pub fn discard_keys() {
    native::discard_keys();
}

/// Replays the file shortcuts pressed in `window` into `events` (that window's input), even
/// if another window took focus before this frame.
pub fn inject_keys(
    window: windows::Win32::Foundation::HWND,
    wants_keyboard: bool,
    events: &mut Vec<Event>,
) {
    let pending = native::take_keys(window.0 as isize);
    if wants_keyboard {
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
            events.retain(|e| !matches!(e, Event::Copy | Event::Cut | Event::Paste(_)));
            events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
    }
}
