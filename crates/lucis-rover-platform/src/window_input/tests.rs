use super::*;
use std::{process::Command, sync::atomic::AtomicUsize, time::Duration};
use windows::{
    Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE,
    },
    core::w,
};

struct Window(HWND);

impl Window {
    fn new() -> Self {
        // SAFETY: This test creates one private message-only window of the built-in STATIC class.
        Self(
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("LucisRoverOwnedInputProbe"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .unwrap(),
        )
    }

    fn destroy(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: This guard owns the live message-only window on its creating test thread.
            unsafe { DestroyWindow(self.0) }.unwrap();
            self.0 = HWND::default();
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[test]
fn keyboard_capture_preserves_clipboard_alternatives_and_modifier_exclusions() {
    for (key, ctrl, shift, expected) in [
        (b'C' as u16, true, false, COPY),
        (b'X' as u16, true, false, CUT),
        (b'V' as u16, true, false, PASTE),
        (VK_INSERT.0, true, false, COPY),
        (VK_INSERT.0, false, true, PASTE),
        (VK_DELETE.0, false, true, SHIFT_DELETE),
        (b'C' as u16, true, true, 0),
        (b'X' as u16, false, false, 0),
        (VK_DELETE.0, true, true, 0),
        (VK_INSERT.0, true, true, 0),
    ] {
        assert_eq!(key_bit(key, ctrl, shift, false), expected);
        assert_eq!(key_bit(key, ctrl, shift, true), 0);
    }
}

#[test]
fn each_window_takes_only_the_shortcuts_pressed_in_it() {
    // Handles no real window uses, so other tests' windows can't interfere.
    let (first, second) = (-11, -12);
    record(first, PASTE);
    record(second, COPY);
    record(second, SHIFT_DELETE);
    let taken = take_keys(first);
    assert!(taken.paste && !taken.copy && !taken.shift_delete);
    assert!(!take_keys(first).paste);
    let taken = take_keys(second);
    assert!(taken.copy && taken.shift_delete && !taken.paste);
    record(first, CUT);
    discard_keys();
    assert!(!take_keys(first).cut);
}

#[test]
fn native_input_owns_registration_and_contains_callback_failure_in_an_owned_child() {
    const MODE: &str = "LUCIS_ROVER_WINDOW_INPUT_PROBE";
    const MARKER: &str = "owned native input lifecycle verified";
    if std::env::var_os(MODE).as_deref() == Some(std::ffi::OsStr::new("1")) {
        crate::desktop::suppress_critical_error_dialogs();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let wake = Wake::new(move |_| {
            if observed.fetch_add(1, Ordering::Relaxed) == 1 {
                panic!("injected input repaint failure");
            }
        });
        assert!(WindowInput::install(0, wake.clone()).is_err());
        let mut window = Window::new();
        let id = window.0.0 as isize;
        let error = std::thread::spawn(move || {
            WindowInput::install(id, Wake::new(|_| {}))
                .err()
                .unwrap()
                .kind()
        })
        .join()
        .unwrap();
        assert_eq!(error, io::ErrorKind::InvalidInput);

        let mut input = WindowInput::install(id, wake).unwrap();
        let state = input.state.clone();
        assert_eq!(main_window(), window.0);
        assert!(WindowInput::install(id, Wake::new(|_| {})).is_err());
        // SAFETY: Synchronous synthetic notices target only this owned message-only window.
        // No real keyboard, clipboard, device or application input is changed.
        unsafe {
            SendMessageW(window.0, WM_DEVICECHANGE, None, None);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(take_device_change());
        assert!(!take_device_change());
        // SAFETY: The second private notice exercises panic containment in the actual callback.
        unsafe {
            SendMessageW(window.0, WM_DEVICECHANGE, None, None);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert!(
            input
                .take_error()
                .unwrap()
                .contains("injected input repaint failure")
        );
        assert!(input.take_error().is_none());
        // SAFETY: Capture stays disabled after its explicit failure; default dispatch still runs.
        unsafe {
            SendMessageW(window.0, WM_DEVICECHANGE, None, None);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        window.destroy();
        assert!(main_window().is_invalid());
        assert!(!state.attached.load(Ordering::Acquire));
        assert_eq!(Arc::strong_count(&state), 2);
        drop(input);
        assert_eq!(Arc::strong_count(&state), 1);

        let mut window = Window::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let mut input = WindowInput::install(
            window.0.0 as isize,
            Wake::new(move |_| {
                observed.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        input.detach().unwrap();
        assert!(main_window().is_invalid());
        // SAFETY: Explicit removal must prevent further capture on the still-live owned window.
        unsafe {
            SendMessageW(window.0, WM_DEVICECHANGE, None, None);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        drop(input);
        window.destroy();
        println!("{MARKER}");
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "window_input::tests::native_input_owns_registration_and_contains_callback_failure_in_an_owned_child",
        "--nocapture",
    ]).env(MODE, "1");
    let output =
        crate::process::capture(&mut command, Duration::from_secs(15), None, 64 * 1024).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        output.stdout,
        output.stderr
    );
    assert!(output.stdout.contains(MARKER), "{}", output.stdout);
}
