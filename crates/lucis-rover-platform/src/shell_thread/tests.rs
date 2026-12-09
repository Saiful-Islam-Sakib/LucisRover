use super::*;
use crate::com::Apartment;
use std::{sync::mpsc, thread, time::Duration};
use windows::{
    Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP},
    core::w,
};

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn native_menu_resources_release_before_thread_close_in_an_owned_child() {
    use crate::{
        context_menu::{ContextMenu, Target},
        testutil::Temp,
    };
    use std::{fs, process::Command, time::Instant};
    use windows::Win32::UI::{
        Shell::{CMF_CANRENAME, CMF_NORMAL},
        WindowsAndMessaging::{
            CreatePopupMenu, DestroyMenu, DispatchMessageW, HMENU, MSG, PM_REMOVE, PeekMessageW,
            TranslateMessage,
        },
    };
    const MODE: &str = "LUCIS_ROVER_NATIVE_MENU_LIFETIME_ROOT";
    const MARKER: &str = "native menu lifetime released";
    struct Popup(HMENU);
    impl Drop for Popup {
        fn drop(&mut self) {
            // SAFETY: This test owns the unshown popup until its actual menu is destroyed.
            unsafe { DestroyMenu(self.0) }.unwrap();
        }
    }
    if let Some(root) = std::env::var_os(MODE) {
        crate::desktop::suppress_critical_error_dialogs();
        let root = std::path::PathBuf::from(root);
        thread::spawn(move || {
            let _apartment = Apartment::sta().unwrap();
            let mut owner = ShellThread::new().unwrap();
            let host = Window::new();
            for target in [
                Target::Items(vec![root.join("native-menu.txt")]),
                Target::Background(root),
            ] {
                let prepared = ContextMenu::new(host.0, &target).unwrap();
                // SAFETY: The private popup is never shown or invoked; real menu interfaces
                // and identifiers stay owned on this initialized, reference-published STA.
                let popup = Popup(unsafe { CreatePopupMenu() }.unwrap());
                // SAFETY: All handles/interfaces remain live through enumeration and release.
                unsafe {
                    prepared
                        .interface()
                        .QueryContextMenu(popup.0, 0, 1, 0x7fff, CMF_NORMAL | CMF_CANRENAME)
                        .ok()
                }
                .unwrap();
                drop(popup);
                drop(prepared);
            }
            let deadline = Instant::now() + TIMEOUT;
            loop {
                let pending = owner.pending(host.0.0 as isize).unwrap();
                if pending.is_empty() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "Native menu retained {pending:?} after release."
                );
                let mut message = MSG::default();
                for _ in 0..256 {
                    // SAFETY: The buffer is owned and only this private thread's queue is drained.
                    if !unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                        break;
                    }
                    // SAFETY: These native messages came from the private thread's own queue.
                    unsafe {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
            owner.close().unwrap();
        })
        .join()
        .unwrap();
        println!("{MARKER}");
        return;
    }
    let temp = Temp::new();
    let file = temp.0.join("native-menu.txt");
    fs::write(&file, b"owned native menu lifetime").unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "shell_thread::tests::native_menu_resources_release_before_thread_close_in_an_owned_child",
        "--nocapture",
    ]).env(MODE, &temp.0);
    let output =
        crate::process::capture(&mut command, Duration::from_secs(20), None, 128 * 1024).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        output.stdout,
        output.stderr
    );
    assert!(output.stdout.contains(MARKER), "{}", output.stdout);
    assert_eq!(fs::read(file).unwrap(), b"owned native menu lifetime");
}

struct Window(HWND);

impl Window {
    fn new() -> Self {
        // SAFETY: The private invisible popup uses the built-in class and no borrowed data.
        Self(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("LucisRoverOwnedShellLifetimeProbe"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        })
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: This test guard owns the live window on its creating thread.
        unsafe { DestroyWindow(self.0) }.unwrap();
    }
}

#[test]
fn shell_reference_counter_retains_native_clients_and_refuses_an_existing_slot() {
    thread::spawn(|| {
        let _apartment = Apartment::sta().unwrap();
        let mut owner = ShellThread::new().unwrap();
        let host = Window::new();
        let baseline = owner.count();
        println!("native shell baseline references: {baseline}");
        // SAFETY: The native API transfers one reference to our private creating thread.
        let external = unsafe { SHGetThreadRef() }.unwrap();
        assert_eq!(owner.count(), baseline + 1);
        assert_eq!(
            owner.pending(host.0.0 as isize).unwrap(),
            Waiting {
                references: 1,
                windows: 0
            }
        );
        assert!(owner.close().unwrap_err().contains("still require"));
        assert!(ShellThread::new().is_err());
        assert_eq!(owner.count(), baseline + 1);
        drop(external);
        assert!(owner.pending(host.0.0 as isize).unwrap().is_empty());
        owner.close().unwrap();
        assert_eq!(owner.count(), 0);
        assert_eq!(
            // SAFETY: Successful close must leave this private thread's slot empty.
            unsafe { SHGetThreadRef() }.err().unwrap().code(),
            E_NOINTERFACE
        );
        println!(
            "native shell owned references: {baseline}; cleared references: {}",
            owner.count()
        );
    })
    .join()
    .unwrap();
}

#[test]
fn shell_wait_counts_invisible_same_thread_windows_but_not_other_threads() {
    thread::spawn(|| {
        let _apartment = Apartment::sta().unwrap();
        let mut owner = ShellThread::new().unwrap();
        let host = Window::new();
        let (ready, ready_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let other = thread::spawn(move || {
            let _window = Window::new();
            ready.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
        });
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        assert!(owner.pending(host.0.0 as isize).unwrap().is_empty());
        let dialog = Window::new();
        assert_eq!(
            owner.pending(host.0.0 as isize).unwrap(),
            Waiting {
                references: 0,
                windows: 1
            }
        );
        drop(dialog);
        assert!(owner.pending(host.0.0 as isize).unwrap().is_empty());
        release.send(()).unwrap();
        other.join().unwrap();
        owner.close().unwrap();
    })
    .join()
    .unwrap();
}
