//! Read-only appearance discovery and best-effort native window decoration.

use windows::Win32::Foundation::HWND;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    None,
    Mica,
    MicaAlt,
    Acrylic,
}

/// The Windows accent color (DWM `AccentColor`, stored as 0xAABBGGRR).
pub fn windows_accent() -> Option<[u8; 3]> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut v: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Both strings are constant/terminated and the output has the declared DWORD size.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut size),
        )
    };
    ok.is_ok()
        .then_some([v as u8, (v >> 8) as u8, (v >> 16) as u8])
}

/// Windows' "Choose your app mode" setting.
pub fn system_dark() -> bool {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        core::w,
    };
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the out-pointers reference live locals of the declared size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

/// Applies a Windows 11 backdrop and frame mode, retaining the older-system fallback.
pub fn apply_backdrop(hwnd: HWND, backdrop: Backdrop, dark: bool) -> bool {
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW,
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows::Win32::UI::Controls::MARGINS;
    if hwnd.0.is_null() {
        return false;
    }
    let kind: DWM_SYSTEMBACKDROP_TYPE = match backdrop {
        Backdrop::None => DWMSBT_NONE,
        Backdrop::Mica => DWMSBT_MAINWINDOW,
        Backdrop::MicaAlt => DWMSBT_TABBEDWINDOW,
        Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
    };
    // SAFETY: The handle is borrowed for these synchronous calls; all attribute/frame
    // pointers reference live values of the specified native layouts and sizes.
    unsafe {
        let dark = windows::core::BOOL::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of_val(&dark) as u32,
        );
        let ok = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const kind).cast(),
            size_of_val(&kind) as u32,
        )
        .is_ok();
        let active = ok && backdrop != Backdrop::None;
        // The material fills the extended frame: the whole window with a backdrop, otherwise
        // just a 1 px strip that keeps the shadow.
        let m = if active {
            // Grown from the bottom: a full sheet (-1) makes DWM draw its own caption buttons.
            MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 20_000,
            }
        } else {
            MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 1,
                cyBottomHeight: 0,
            }
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        active
    }
}

/// Best-effort rounded corners and drop shadow for a captionless window.
pub fn style_window(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{
        DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows::Win32::UI::Controls::MARGINS;
    // SAFETY: The handle is borrowed for synchronous native calls; the preference/frame
    // pointers reference live values with their declared native sizes.
    unsafe {
        let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const pref).cast(),
            size_of_val(&pref) as u32,
        );
        let m = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

/// Gives this thread's top-level window titled `title` the captionless touches of
/// [`style_window`] (rounded corners, drop shadow). Returns `false` while no such window exists.
pub fn style_window_titled(title: &str) -> bool {
    window_titled(title)
        .inspect(|&hwnd| style_window(hwnd))
        .is_some()
}

/// This thread's top-level window titled `title`, if it exists yet.
pub fn window_titled(title: &str) -> Option<HWND> {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
    use windows::core::HSTRING;
    let title = HSTRING::from(title);
    let mut after = None;
    loop {
        // SAFETY: `title` is a live terminated string; `after` is None or a handle FindWindowExW
        // returned, used only as the search's starting point.
        let Ok(hwnd) = (unsafe { FindWindowExW(None, after, None, &title) }) else {
            return None;
        };
        if hwnd.is_invalid() {
            return None;
        }
        // SAFETY: Reads the owning thread of a handle just returned; a stale handle yields 0.
        if unsafe { GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId() } {
            return Some(hwnd);
        }
        after = Some(hwnd);
    }
}

/// Whether a screen rectangle in physical pixels overlaps a connected monitor.
pub fn on_a_monitor(left: i32, top: i32, right: i32, bottom: i32) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    // SAFETY: The rectangle is a live local of the declared type; the call only reads it.
    !unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }.is_invalid()
}
