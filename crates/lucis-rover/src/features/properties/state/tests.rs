use super::*;
use crate::features::properties::edits::{Action, Change, Completion};
use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-properties-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fs::write(fixture.0.join("a.txt"), [b'a'; 17]).unwrap();
        fs::create_dir(fixture.0.join("sub")).unwrap();
        fs::write(fixture.0.join("sub").join("b.txt"), [b'b'; 5]).unwrap();
        fixture
    }

    fn file(&self) -> PathBuf {
        self.0.join("a.txt")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned Properties fixture cleanup failed: {error}");
        }
    }
}

fn finish(state: &mut Properties) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(state.poll());
        if !state.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Properties read did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish_edit(state: &mut Properties) -> Completion {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        assert!(state.poll().is_empty());
        if let Some(completion) = state.poll_edit(&Wake::new(|_| {})) {
            return completion;
        }
        assert!(Instant::now() < deadline, "Properties edit did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn linux_snapshot() -> props::State {
    props::State {
        item: Some(props::Item {
            linux: Some(Ok(crate::wsl::LinuxMeta {
                mode: 0o644,
                user: "me".into(),
                group: "me".into(),
                kind: "regular file".into(),
                inode: 1234,
                ..Default::default()
            })),
            ..Default::default()
        }),
        totals: props::Totals {
            done: true,
            ..Default::default()
        },
    }
}

#[test]
fn actual_native_facts_and_folder_totals_reach_the_owned_snapshot() {
    let fixture = Fixture::new();
    let mut state = Properties::default();
    let wake = Wake::new(|_| {});
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    let item = window.facts.item.as_ref().unwrap();
    assert!(!window.reading && !item.is_dir && window.message.is_none());
    assert_eq!(item.size, 17);
    assert_eq!(item.links, Some(1));
    assert!(window.facts.totals.done);
    assert_eq!(window.facts.totals.files, 1);
    assert_eq!(window.facts.totals.size, 17);

    state.open(vec![fixture.0.clone()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(window.facts.item.as_ref().unwrap().is_dir);
    assert!(!window.reading && window.facts.totals.done);
    assert_eq!(window.facts.totals.files, 2);
    assert_eq!(window.facts.totals.folders, 1);
    assert_eq!(window.facts.totals.size, 22);
}

#[test]
fn missing_native_metadata_does_not_become_a_successful_empty_file() {
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing.txt");
    let mut state = Properties::default();
    state
        .open(vec![missing.clone()], &Wake::new(|_| {}))
        .unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(
        window.facts.item.is_none(),
        "Missing metadata was replaced with a successful zero-valued file"
    );
    assert_eq!(window.facts.totals.unreadable, 1);
    assert_eq!(window.facts.totals.errors.len(), 1);
    assert!(window.facts.totals.errors[0].contains(&missing.display().to_string()));
    fs::File::create_new(&missing).unwrap();
    state.open(vec![missing], &Wake::new(|_| {})).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert_eq!(window.facts.item.as_ref().unwrap().size, 0);
    assert_eq!(window.facts.totals.files, 1);
    assert!(window.facts.totals.errors.is_empty() && window.facts.totals.done);

    let unavailable = fixture.0.join("unavailable.txt");
    state
        .open(vec![fixture.file(), unavailable], &Wake::new(|_| {}))
        .unwrap();
    assert!(finish(&mut state).is_empty());
    let totals = &state.window.as_ref().unwrap().facts.totals;
    assert_eq!((totals.files, totals.size, totals.unreadable), (1, 17, 1));
    assert!(totals.done && !totals.errors.is_empty());
}

#[test]
fn refresh_close_and_reopen_keep_one_live_slot_and_reject_same_path_old_facts() {
    let fixture = Fixture::new();
    let (queued_tx, queued_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let completed = Arc::new(AtomicBool::new(false));
    let worker_completed = completed.clone();
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && completed.load(Ordering::Acquire) {
            queued_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let mut state = Properties::default();
    state
        .open_with(
            vec![fixture.file()],
            &wake,
            move |paths, cancel, publish| {
                let result = props::gather(paths, cancel.flag(), publish);
                worker_completed.store(true, Ordering::Release);
                result
            },
        )
        .unwrap();
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    fs::write(fixture.file(), [b'c'; 29]).unwrap();
    state
        .open_with(
            vec![fixture.0.join("sub").join("b.txt")],
            &Wake::new(|_| {}),
            |_, _, _| panic!("An obsolete pending Properties read ran"),
        )
        .unwrap();
    state.close();
    assert!(state.window.is_none() && state.query.is_busy());
    state
        .open(vec![fixture.file()], &Wake::new(|_| {}))
        .unwrap();
    assert!(state.poll().is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(window.reading && window.facts.item.is_none());
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert_eq!(window.paths, [fixture.file()]);
    assert_eq!(window.facts.item.as_ref().unwrap().size, 29);
    assert!(window.facts.totals.done && !window.reading);
}

#[test]
fn closed_reads_cancel_before_native_collection_and_retain_late_failures() {
    let fixture = Fixture::new();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            panic!("closed Properties final wake failure");
        }
    });
    let mut state = Properties::default();
    state
        .open_with(vec![fixture.file()], &wake, move |paths, cancel, _| {
            started_tx.send(cancel.clone()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            props::gather(paths, cancel.flag(), |_| {
                panic!("Cancelled native Properties collection published data")
            })
        })
        .unwrap();
    let cancel = started_rx.recv_timeout(TIMEOUT).unwrap();
    state.close();
    assert!(cancel.is_cancelled() && state.query.is_busy());
    release_tx.send(()).unwrap();
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("closed Properties final wake failure"));
    assert!(state.window.is_none() && state.poll().is_empty());
}

#[test]
fn progress_wakes_the_owner_without_backpressuring_collection_or_finishing_early() {
    let fixture = Fixture::new();
    let (published_tx, published_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let wakes = Arc::new(AtomicU64::new(0));
    let observed = wakes.clone();
    let wake = Wake::new(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let mut state = Properties::default();
    state
        .open_with(vec![fixture.file()], &wake, move |_, _, publish| {
            let mut snapshot = props::State::default();
            for size in 1..=128 {
                snapshot.totals.size = size;
                publish(&snapshot);
            }
            published_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            snapshot.totals.done = true;
            snapshot
        })
        .unwrap();
    published_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(wakes.load(Ordering::Relaxed) > 0);
    assert!(state.poll().is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(window.reading && !window.facts.totals.done);
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(!window.reading && window.facts.totals.done);
    assert_eq!(window.facts.totals.size, 128);
}

#[test]
fn active_read_failure_retains_partial_facts_without_an_infinite_spinner_and_can_retry() {
    let fixture = Fixture::new();
    let mut state = Properties::default();
    let wake = Wake::new(|_| {});
    state
        .open_with(vec![fixture.file()], &wake, |_, _, publish| {
            let partial = props::State {
                item: Some(props::Item {
                    size: 17,
                    ..Default::default()
                }),
                ..Default::default()
            };
            publish(&partial);
            panic!("Properties collection failed after partial data");
        })
        .unwrap();
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1);
    let window = state.window.as_ref().unwrap();
    assert!(!window.reading && !window.facts.totals.done);
    assert_eq!(window.facts.item.as_ref().unwrap().size, 17);
    let error = window.message.as_ref().unwrap();
    assert!(error.contains("partial data") && error.contains("incomplete"));
    assert!(state.poll().is_empty());
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(window.message.is_none() && window.facts.totals.done && !window.reading);
}

#[test]
fn owned_native_attribute_and_unblock_changes_refresh_facts_without_changing_file_bytes() {
    let fixture = Fixture::new();
    let mut stream = fixture.file().into_os_string();
    stream.push(":Zone.Identifier");
    fs::write(&stream, "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    let wake = Wake::new(|_| {});
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    for on in [true, false] {
        state
            .submit(Change::Attr(props::READONLY, on), &wake)
            .unwrap();
        let completion = finish_edit(&mut state);
        assert!(!completion.failed && completion.notice.is_none());
        assert_eq!(completion.path, fixture.file());
        assert!(completion.changes.affects(&fixture.0));
        assert!(finish(&mut state).is_empty());
        let item = state.window.as_ref().unwrap().facts.item.as_ref().unwrap();
        assert_eq!(item.attrs & props::READONLY != 0, on);
    }
    state.submit(Change::Unblock, &wake).unwrap();
    assert!(!finish_edit(&mut state).failed);
    assert!(finish(&mut state).is_empty());
    let item = state.window.as_ref().unwrap().facts.item.as_ref().unwrap();
    assert!(item.streams.is_empty());
    assert_eq!(fs::read(fixture.file()).unwrap(), [b'a'; 17]);
}

#[test]
fn properties_replaced_target_does_not_receive_a_stale_attribute_edit() {
    let fixture = Fixture::new();
    let wake = Wake::new(|_| {});
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let original = fixture.0.join("original.txt");
    fs::rename(fixture.file(), &original).unwrap();
    fs::write(fixture.file(), b"owned replacement").unwrap();
    state
        .submit(Change::Attr(props::READONLY, true), &wake)
        .unwrap();
    let completion = finish_edit(&mut state);
    let replacement_readonly = fs::metadata(fixture.file())
        .unwrap()
        .permissions()
        .readonly();
    if replacement_readonly {
        props::set_attr(&fixture.file(), props::READONLY, false).unwrap();
    }
    assert!(
        completion.failed,
        "A stale Properties edit reported success"
    );
    assert!(completion.notice.as_ref().unwrap().contains("replaced"));
    assert!(state.window.as_ref().unwrap().edit_blocked);
    assert!(
        !replacement_readonly,
        "The replacement's attributes were changed"
    );
    assert!(!fs::metadata(&original).unwrap().permissions().readonly());
    assert_eq!(fs::read(original).unwrap(), [b'a'; 17]);
    assert_eq!(fs::read(fixture.file()).unwrap(), b"owned replacement");
}

#[test]
fn properties_replaced_target_keeps_its_zone_stream_after_accepted_edit() {
    let fixture = Fixture::new();
    let wake = Wake::new(|_| {});
    let mut stream = fixture.file().into_os_string();
    stream.push(":Zone.Identifier");
    fs::write(&stream, b"owned original zone").unwrap();
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    state
        .submit_with(Change::Unblock, &wake, move |request| {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            request.run()
        })
        .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let original = fixture.0.join("original.txt");
    fs::rename(fixture.file(), &original).unwrap();
    fs::write(fixture.file(), b"owned replacement").unwrap();
    fs::write(&stream, b"owned replacement zone").unwrap();
    release_tx.send(()).unwrap();
    let completion = finish_edit(&mut state);
    let mut original_stream = original.into_os_string();
    original_stream.push(":Zone.Identifier");
    assert!(completion.failed, "A stale Unblock edit reported success");
    assert!(completion.notice.as_ref().unwrap().contains("replaced"));
    assert_eq!(fs::read(stream).unwrap(), b"owned replacement zone");
    assert_eq!(fs::read(original_stream).unwrap(), b"owned original zone");
    assert_eq!(fs::read(fixture.file()).unwrap(), b"owned replacement");
}

#[test]
fn close_reopen_and_quit_guards_retain_an_accepted_edit_until_actual_exit() {
    let fixture = Fixture::new();
    let wake = Wake::new(|_| {});
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let (started_tx, started_rx) = mpsc::channel();
    let (work_tx, work_rx) = mpsc::channel();
    let (queued_tx, queued_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::channel();
    let exit_rx = Mutex::new(exit_rx);
    let owner = thread::current().id();
    let edit_wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            queued_tx.send(()).unwrap();
            exit_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    state
        .submit_with(
            Change::Attr(props::READONLY, true),
            &edit_wake,
            move |request| {
                started_tx.send(()).unwrap();
                work_rx.recv_timeout(TIMEOUT).unwrap();
                request.run()
            },
        )
        .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    state.block_edits();
    state.close();
    let other = fixture.0.join("sub").join("b.txt");
    state.open(vec![other.clone()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    assert!(state.is_editing() && !state.accepts_edits());
    assert!(
        state
            .submit(Change::Unblock, &wake)
            .unwrap_err()
            .contains("Keep running")
    );
    state.keep_running();
    assert!(
        state
            .submit(Change::Unblock, &wake)
            .unwrap_err()
            .contains("finish")
    );
    work_tx.send(()).unwrap();
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(state.poll_edit(&wake).is_none());
    assert!(state.is_editing());
    exit_tx.send(()).unwrap();
    let completion = finish_edit(&mut state);
    assert!(!completion.failed && completion.notice.is_some());
    assert_eq!(completion.path, fixture.file());
    assert!(completion.changes.affects(&fixture.0) && !completion.changes.affects(&other));
    assert_eq!(
        state.window.as_ref().unwrap().paths.as_slice(),
        std::slice::from_ref(&other)
    );
    assert!(
        fs::metadata(fixture.file())
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(!fs::metadata(other).unwrap().permissions().readonly());
    assert!(state.poll_edit(&wake).is_none());
    props::set_attr(&fixture.file(), props::READONLY, false).unwrap();
}

#[test]
fn linux_edits_capture_immutable_intent_and_preserve_domain_and_late_exit_errors() {
    let wake = Wake::new(|_| {});
    let native_path = PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\a b");
    let mut state = Properties::default();
    state
        .open_with(vec![native_path.clone()], &wake, |_, _, _| linux_snapshot())
        .unwrap();
    assert!(finish(&mut state).is_empty());
    let edit = state.window.as_mut().unwrap().linux.as_mut().unwrap();
    edit.mode = 0o700;
    edit.user = "other".into();
    edit.recursive = true;
    edit.as_root = true;
    let (captured_tx, captured_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let owner = thread::current().id();
    let late = Wake::new(move |_| {
        if thread::current().id() != owner {
            panic!("Linux edit late wake failure");
        }
    });
    state
        .submit_with(Change::Linux, &late, move |request| {
            captured_tx.send(request).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            Err("Linux command reported partial changes".into())
        })
        .unwrap();
    let request = captured_rx.recv_timeout(TIMEOUT).unwrap();
    let draft = state.window.as_mut().unwrap().linux.as_mut().unwrap();
    draft.mode = 0o777;
    draft.user = "changed-after-submit".into();
    assert_eq!(request.path, native_path);
    let Action::Linux {
        distro,
        path,
        reviewed,
        mode,
        owner,
        recursive,
        as_root,
    } = request.action
    else {
        panic!("Linux submission changed into a native operation");
    };
    assert_eq!(distro, "Ubuntu");
    assert_eq!(path, "/home/me/a b");
    assert_eq!((reviewed.inode, reviewed.mode), (1234, 0o644));
    assert_eq!(mode, Some(0o700));
    assert_eq!(owner, Some(("other".into(), "me".into())));
    assert!(recursive && as_root);
    state.close();
    release_tx.send(()).unwrap();
    let completion = finish_edit(&mut state);
    let notice = completion.notice.unwrap();
    assert!(
        completion.failed
            && notice.contains("partial changes")
            && notice.contains("late wake failure")
    );
    assert!(state.window.is_none() && !state.is_editing());
}

#[test]
fn confirmed_native_changes_survive_a_late_wake_failure_and_refresh_the_snapshot() {
    let fixture = Fixture::new();
    let wake = Wake::new(|_| {});
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    let owner = thread::current().id();
    state
        .submit(
            Change::Attr(props::READONLY, true),
            &Wake::new(move |_| {
                if thread::current().id() != owner {
                    panic!("confirmed Properties edit late wake failure");
                }
            }),
        )
        .unwrap();
    let completion = finish_edit(&mut state);
    let notice = completion.notice.unwrap();
    assert!(
        completion.failed && notice.contains("was applied") && notice.contains("late wake failure")
    );
    assert!(finish(&mut state).is_empty());
    let window = state.window.as_ref().unwrap();
    assert!(!window.edit_blocked && window.message.as_ref().unwrap().contains("was applied"));
    assert_ne!(
        window.facts.item.as_ref().unwrap().attrs & props::READONLY,
        0
    );
    props::set_attr(&fixture.file(), props::READONLY, false).unwrap();
}

#[test]
fn an_unreported_native_effect_blocks_retry_until_explicit_refresh() {
    let fixture = Fixture::new();
    let wake = Wake::new(|_| {});
    let mut state = Properties::default();
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    state
        .submit_with(Change::Attr(props::READONLY, true), &wake, |request| {
            request.run().unwrap();
            panic!("Properties worker lost its report after a real change")
        })
        .unwrap();
    let completion = finish_edit(&mut state);
    assert!(completion.failed && completion.changes.affects(&fixture.0));
    assert!(completion.notice.unwrap().contains("weren't confirmed"));
    let window = state.window.as_ref().unwrap();
    assert!(window.edit_blocked && window.message.as_ref().unwrap().contains("lost its report"));
    assert!(
        fs::metadata(fixture.file())
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(
        state
            .submit(Change::Attr(props::READONLY, false), &wake)
            .unwrap_err()
            .contains("Refresh")
    );
    state.open(vec![fixture.file()], &wake).unwrap();
    assert!(finish(&mut state).is_empty());
    state
        .submit(Change::Attr(props::READONLY, false), &wake)
        .unwrap();
    assert!(!finish_edit(&mut state).failed);
    assert!(finish(&mut state).is_empty());
    assert!(
        !fs::metadata(fixture.file())
            .unwrap()
            .permissions()
            .readonly()
    );
    assert_eq!(fs::read(fixture.file()).unwrap(), [b'a'; 17]);
}

#[test]
fn linux_edits_reject_unrepresentable_native_paths_before_starting_any_command() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let wake = Wake::new(|_| {});
    let units: Vec<_> = r"\\wsl.localhost\Ubuntu\home\me\"
        .encode_utf16()
        .chain([0xd800])
        .collect();
    let mut state = Properties::default();
    state
        .open_with(
            vec![PathBuf::from(OsString::from_wide(&units))],
            &wake,
            |_, _, _| linux_snapshot(),
        )
        .unwrap();
    assert!(finish(&mut state).is_empty());
    state.window.as_mut().unwrap().linux.as_mut().unwrap().mode = 0o600;
    let error = state
        .submit_with(Change::Linux, &wake, |_| {
            panic!("A lossy display alias reached a Linux permission command")
        })
        .unwrap_err();
    assert!(error.contains("data loss") && !state.is_editing());
}
