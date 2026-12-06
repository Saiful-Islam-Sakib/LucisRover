//! Catches Ctrl+C / Ctrl+X / Ctrl+V / Shift+Delete before egui-winit turns them into clipboard
//! events. egui-winit swallows the key presses, drops Ctrl+V entirely when the clipboard holds
//! files instead of text, and reports Shift+Delete as "cut". A window subclass records the real
//! keys, and [`inject`] replays them as ordinary key events while no text field has focus.

use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
};

use eframe::egui::{self, Event, Key, Modifiers, RawInput};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            GetKeyState, VK_CONTROL, VK_DELETE, VK_INSERT, VK_MENU, VK_SHIFT,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{WM_DEVICECHANGE, WM_KEYDOWN, WM_RBUTTONDOWN, WM_RBUTTONUP},
    },
};

const MK_SHIFT: usize = 0x0004;
const COPY: u32 = 1;
const CUT: u32 = 2;
const PASTE: u32 = 4;
const SHIFT_DELETE: u32 = 8;

static PENDING: AtomicU32 = AtomicU32::new(0);
static DEVICE_CHANGE: AtomicBool = AtomicBool::new(false);
static CTX: OnceLock<egui::Context> = OnceLock::new();
static MAIN: AtomicIsize = AtomicIsize::new(0);
static SHIFT_CLICK: AtomicBool = AtomicBool::new(false);
static RELEASE: AtomicBool = AtomicBool::new(false);

/// The app's top-level window, used as the owner of shell dialogs.
pub fn main_window() -> HWND {
    HWND(MAIN.load(Ordering::Relaxed) as *mut _)
}

pub fn install(window: &impl HasWindowHandle, ctx: &egui::Context) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let _ = CTX.set(ctx.clone());
    MAIN.store(h.hwnd.get(), Ordering::Relaxed);
    crate::chrome::style_window(HWND(h.hwnd.get() as *mut _));
    unsafe {
        let _ = SetWindowSubclass(HWND(h.hwnd.get() as *mut _), Some(subclass), 1, 0);
    }
}

fn down(vk: u16) -> bool {
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP {
        SHIFT_CLICK.store(wparam.0 & MK_SHIFT != 0, Ordering::Relaxed);
    } else if msg == WM_DEVICECHANGE {
        DEVICE_CHANGE.store(true, Ordering::Relaxed);
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    } else if msg == WM_KEYDOWN {
        let (ctrl, shift, alt) = (down(VK_CONTROL.0), down(VK_SHIFT.0), down(VK_MENU.0));
        let key = wparam.0 as u16;
        let bit = match key {
            _ if alt => 0,
            k if k == u16::from(b'C') && ctrl && !shift => COPY,
            k if k == u16::from(b'X') && ctrl && !shift => CUT,
            k if k == u16::from(b'V') && ctrl && !shift => PASTE,
            k if k == VK_INSERT.0 && ctrl && !shift => COPY,
            k if k == VK_INSERT.0 && shift && !ctrl => PASTE,
            k if k == VK_DELETE.0 && shift && !ctrl => SHIFT_DELETE,
            _ => 0,
        };
        if bit != 0 {
            PENDING.fetch_or(bit, Ordering::Relaxed);
            if let Some(ctx) = CTX.get() {
                ctx.request_repaint();
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Whether Shift was held during the last right-click (egui's modifier state can lag behind a
/// click, and Shift may already be released by the time the frame runs).
pub fn shift_held() -> bool {
    SHIFT_CLICK.load(Ordering::Relaxed) || down(VK_SHIFT.0)
}

pub fn take_device_change() -> bool {
    DEVICE_CHANGE.swap(false, Ordering::Relaxed)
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
    let pending = PENDING.swap(0, Ordering::Relaxed);
    if pending == 0 || ctx.egui_wants_keyboard_input() {
        return;
    }
    let ctrl = Modifiers::CTRL.plus(Modifiers::COMMAND);
    for (bit, key, modifiers) in [
        (COPY, Key::C, ctrl),
        (CUT, Key::X, ctrl),
        (PASTE, Key::V, ctrl),
        (SHIFT_DELETE, Key::Delete, Modifiers::SHIFT),
    ] {
        if pending & bit != 0 {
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
