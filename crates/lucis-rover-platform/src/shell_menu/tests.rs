use super::*;
use std::{process::Command, sync::mpsc, time::Duration};

thread_local! {
    static RETAINED_REFERENCE: RefCell<Option<(windows::core::IUnknown, Arc<std::sync::atomic::AtomicBool>)>> =
        const { RefCell::new(None) };
}

unsafe extern "system" fn release_reference(_: HWND, _: u32, timer: usize, _: u32) {
    let release = RETAINED_REFERENCE.with(|reference| {
        reference
            .borrow()
            .as_ref()
            .is_some_and(|(_, release)| release.load(Ordering::Acquire))
    });
    if release {
        RETAINED_REFERENCE.with(|reference| reference.borrow_mut().take());
        if let Err(error) =
            // SAFETY: This callback owns the exact private creating-thread timer.
            unsafe { windows::Win32::UI::WindowsAndMessaging::KillTimer(None, timer) }
        {
            record_failure(format!(
                "Couldn't stop the owned lifetime-test timer: {error}"
            ));
        }
    }
}

#[test]
fn shutdown_cancellation_and_failure_retain_native_references_and_windows_in_an_owned_child() {
    use std::{sync::atomic::AtomicBool, time::Instant};
    use windows::Win32::UI::{
        Shell::SHGetThreadRef,
        WindowsAndMessaging::{SetTimer, WM_CLOSE},
    };
    const MODE: &str = "LUCIS_ROVER_SHELL_LIFETIME_PROBE";
    const MARKER: &str = "owned native shell lifetime verified";
    const TIMEOUT: Duration = Duration::from_secs(10);
    if std::env::var_os(MODE).as_deref() == Some(std::ffi::OsStr::new("1")) {
        crate::desktop::suppress_critical_error_dialogs();
        for trigger in 0..3 {
            for release_first in [false, true] {
                let (tx, rx) = mpsc::channel();
                let (out, events) = mpsc::channel();
                let (ready, ready_rx) = mpsc::channel();
                let release = Arc::new(AtomicBool::new(false));
                let worker_release = release.clone();
                let signal = Signal::new().unwrap();
                let worker_signal = signal.clone();
                let cancel = CancelToken::default();
                let worker_cancel = cancel.clone();
                assert!(
                    tx.send(Work::Request(
                        1,
                        Request::Probe(Box::new(move || {
                            // SAFETY: This private STA owns the returned reference, invisible
                            // built-in popup and timer. No shell verb or user input is invoked.
                            unsafe {
                                let reference =
                                    SHGetThreadRef().map_err(|error| error.to_string())?;
                                RETAINED_REFERENCE.with(|held| {
                                    *held.borrow_mut() = Some((reference, worker_release));
                                });
                                let window = CreateWindowExW(
                                    WINDOW_EX_STYLE(0),
                                    w!("STATIC"),
                                    w!("LucisRoverOwnedShellDialogProbe"),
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
                                .map_err(|error| error.to_string())?;
                                if SetTimer(None, 0, 10, Some(release_reference)) == 0 {
                                    return Err(
                                        "Couldn't create the owned lifetime-test timer.".into()
                                    );
                                }
                                ready.send(window.0 as isize).unwrap();
                            }
                            Ok(())
                        }))
                    ))
                    .is_ok()
                );
                let worker = std::thread::spawn(move || {
                    run(rx, out, Wake::new(|_| {}), worker_signal, worker_cancel)
                });
                let window = ready_rx.recv_timeout(TIMEOUT).unwrap();
                loop {
                    if let Event::Returned(1, result) = events.recv_timeout(TIMEOUT).unwrap() {
                        result.unwrap();
                        break;
                    }
                }
                match trigger {
                    0 => assert!(tx.send(Work::Stop).is_ok()),
                    1 => cancel.cancel(),
                    _ => assert!(
                        tx.send(Work::Request(
                            2,
                            Request::Probe(Box::new(|| {
                                panic!("injected retained shell failure");
                            }))
                        ))
                        .is_ok()
                    ),
                }
                signal.notify().unwrap();
                let expect_wait = |references, windows| {
                    let deadline = Instant::now() + TIMEOUT;
                    loop {
                        let event = events
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                            .unwrap();
                        match event {
                            Event::Waiting(Ok(waiting)) => {
                                assert_ne!(trigger, 2);
                                if waiting
                                    == (Waiting {
                                        references,
                                        windows,
                                    })
                                {
                                    break;
                                }
                            }
                            Event::Waiting(Err(error)) => {
                                assert_eq!(trigger, 2, "{error}");
                                assert!(
                                    error.contains("injected retained shell failure"),
                                    "{error}"
                                );
                                if error.contains(&format!(
                                    "{references} native reference(s) and {windows} window(s)"
                                )) {
                                    break;
                                }
                            }
                            Event::Returned(_, Err(error)) => panic!("{error}"),
                            _ => {}
                        }
                    }
                    assert!(
                        !worker.is_finished(),
                        "The shell exited while native work remained."
                    );
                };
                expect_wait(1, 1);
                if release_first {
                    release.store(true, Ordering::Release);
                    expect_wait(0, 1);
                }
                // SAFETY: The exact invisible fixture handle belongs to our retained worker.
                unsafe {
                    PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0))
                }
                .unwrap();
                if !release_first {
                    expect_wait(1, 0);
                    release.store(true, Ordering::Release);
                }
                let deadline = Instant::now() + TIMEOUT;
                while !worker.is_finished() {
                    assert!(
                        Instant::now() < deadline,
                        "Native shell teardown did not settle."
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                let result = worker.join().unwrap();
                if trigger == 2 {
                    assert!(
                        result
                            .unwrap_err()
                            .contains("injected retained shell failure")
                    );
                } else {
                    result.unwrap();
                }
            }
        }
        println!("{MARKER}");
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "shell_menu::tests::shutdown_cancellation_and_failure_retain_native_references_and_windows_in_an_owned_child",
        "--nocapture",
    ]).env(MODE, "1");
    let output =
        crate::process::capture(&mut command, Duration::from_secs(45), None, 128 * 1024).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        output.stdout,
        output.stderr
    );
    assert!(output.stdout.contains(MARKER), "{}", output.stdout);
}

#[test]
fn intercepted_commands_retain_the_original_native_target_and_folder() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let origin = PathBuf::from(r"C:\owned");
    let native = origin.join(OsString::from_wide(&[0xd800, b'x' as u16]));
    let mut target = Target::Items(vec![native.clone()]);
    let replies: Vec<_> = [
        ("cut", Action::CutItems),
        ("copy", Action::CopyItems),
        ("paste", Action::Paste),
        ("delete", Action::Trash),
        ("rename", Action::Rename),
        ("newfolder", Action::NewFolder),
        ("refresh", Action::Refresh),
    ]
    .into_iter()
    .map(|(verb, command)| {
        (
            intercept(Some(verb), &target, Some(&origin))
                .unwrap()
                .unwrap(),
            command,
        )
    })
    .collect();
    if let Target::Items(paths) = &mut target {
        paths.clear();
    }
    for (reply, command) in replies {
        assert_eq!(
            reply,
            Reply::Run {
                command,
                target: Target::Items(vec![native.clone()]),
                origin: Some(origin.clone()),
            }
        );
    }
}

#[test]
fn intercepted_open_reports_inspection_failure_instead_of_dispatching_a_fallback() {
    let target = Target::Items(vec![std::path::PathBuf::from(
        "C:\\owned\\invalid\0menu-target",
    )]);
    let error = intercept(Some("open"), &target, None).err().unwrap();
    assert!(error.contains("inspect"), "{error}");
}

#[test]
fn native_window_callback_contains_panics_in_an_owned_child() {
    const MODE: &str = "LUCIS_ROVER_SHELL_CALLBACK_PROBE";
    const MARKER: &str = "contained native shell callback panic";
    if std::env::var_os(MODE).as_deref() == Some(std::ffi::OsStr::new("1")) {
        crate::desktop::suppress_critical_error_dialogs();
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::channel();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second_ran = ran.clone();
        assert!(
            tx.send(Work::Request(
                1,
                Request::Probe(Box::new(|| { panic!("injected shell callback panic") }))
            ))
            .is_ok()
        );
        assert!(
            tx.send(Work::Request(
                2,
                Request::Probe(Box::new(move || {
                    second_ran.store(true, Ordering::Relaxed);
                    Ok(())
                }))
            ))
            .is_ok()
        );
        HOST.with(|host| {
            *host.borrow_mut() = Some(Host {
                rx,
                out,
                wake: Wake::new(|_| {}),
                cancel: CancelToken::default(),
                stopping: Cell::new(false),
                hwnd: HWND::default(),
            });
        });
        // SAFETY: The private probe has no shell objects or real windows/verbs; the
        // callback must contain the injected panic before returning through its ABI.
        unsafe {
            wndproc(HWND::default(), WM_APP, WPARAM(0), LPARAM(0));
            wndproc(HWND::default(), WM_APP, WPARAM(0), LPARAM(0));
        }
        assert!(!BUSY.get() && !ran.load(Ordering::Relaxed));
        let failure = CALLBACK_FAILURE
            .with(|failure| failure.borrow_mut().take())
            .unwrap();
        assert!(failure.contains("injected shell callback panic"));
        let events: Vec<_> = events.try_iter().collect();
        assert!(matches!(events.as_slice(), [Event::Started(1)]));
        HOST.with(|host| host.borrow_mut().take());
        println!("{MARKER}");
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "shell_menu::tests::native_window_callback_contains_panics_in_an_owned_child",
            "--nocapture",
        ])
        .env(MODE, "1");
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
