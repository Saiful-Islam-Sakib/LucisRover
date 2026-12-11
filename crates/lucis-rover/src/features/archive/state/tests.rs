use super::*;
use crate::archive::{
    RawEntry,
    tests::{Temp, gzip},
};
use std::{
    cell::Cell,
    fs,
    io::Write,
    sync::{
        Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn restored_archive_folders_keep_case_sensitive_navigation_and_refresh_without_extracting() {
    let temp = Temp::new("archive-provider-tab");
    let source = temp.0.join("sample.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&source).unwrap());
    for name in ["docs/ReadMe", "docs/readme", "root.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let original = fs::read(&source).unwrap();
    let location = ArchiveLocation::root(source).child("docs").unwrap();
    let mut state = ArchiveState::deferred(location.clone());
    state.start_deferred(&quiet());
    assert!(settle(&mut state).is_empty());
    assert_eq!(state.location(), Some(&location));
    assert_eq!(state.entry_count(), Some(2));
    assert_ne!(
        state.listing.as_ref().unwrap().entries[0].name,
        state.listing.as_ref().unwrap().entries[1].name
    );
    state.up();
    assert_eq!(state.location().unwrap().member(), "");
    state.back();
    assert_eq!(state.location(), Some(&location));
    state.forward();
    assert_eq!(state.location().unwrap().member(), "");
    state.enter("docs");
    assert!(!state.can_forward());
    state.select(usize::MAX);
    assert_eq!(state.selected, 1);
    state.refresh(&quiet()).unwrap();
    assert!(settle(&mut state).is_empty());
    assert_eq!(state.location(), Some(&location));
    assert_eq!(state.entry_count(), Some(2));
    assert_eq!(state.selected, 1);
    state.enter("..");
    assert_eq!(state.location(), Some(&location));
    assert!(state.error.is_some());
    assert_eq!(fs::read(state.path().unwrap()).unwrap(), original);
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
}

#[test]
fn shutdown_keeps_archive_catalog_exit_owned_and_blocks_late_frame_restarts() {
    let mut state = ArchiveState::default();
    let (release, blocked) = mpsc::channel();
    let (send, received) = mpsc::channel();
    state
        .start_catalog("owned.zip".into(), &quiet(), move |cancel| {
            send.send(cancel.clone()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(data("late.txt"))
        })
        .unwrap();
    let cancel = received.recv_timeout(Duration::from_secs(5)).unwrap();
    state.shutdown_catalog();
    let generation = state.catalog_task.as_ref().unwrap().generation();
    assert!(cancel.is_cancelled() && state.loading());
    state.start_deferred(&quiet());
    assert_eq!(
        state.catalog_task.as_ref().unwrap().generation(),
        generation
    );
    state.keep_running();
    state.start_deferred(&quiet());
    assert_eq!(
        state.catalog_task.as_ref().unwrap().generation(),
        generation
    );
    release.send(()).unwrap();
    assert!(settle(&mut state).is_empty());
    assert!(state.catalog.is_none() && state.error.is_none());
    state
        .start_catalog("next.zip".into(), &quiet(), |_| Ok(data("next.txt")))
        .unwrap();
    assert!(settle(&mut state).is_empty());
    assert_eq!(state.selected_entry().unwrap().name, "next.txt");
}

#[test]
fn tab_opens_capture_their_archive_and_survive_disposing_the_tab_and_switching_the_browser() {
    let temp = Temp::new("archive-tab-open");
    let source = temp.0.join("notes.txt.gz");
    fs::write(&source, gzip(b"original archive")).unwrap();
    let (release, blocked) = mpsc::channel();
    let (opened, observed) = mpsc::channel();
    let location = ArchiveLocation::root(source.clone());
    let tab = ArchiveState::deferred(location);
    let mut owner = ArchiveState::default();
    owner
        .open_file_at_using(
            source,
            "notes.txt".into(),
            temp.0.clone(),
            &quiet(),
            move |path| {
                assert_eq!(fs::read(path).unwrap(), b"original archive");
                opened.send(path.to_path_buf()).unwrap();
                blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            },
        )
        .unwrap();
    let output = observed.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(tab);
    owner
        .start_catalog("different.zip".into(), &quiet(), |_| {
            Ok(data("different.txt"))
        })
        .unwrap();
    assert!(owner.opening());
    owner.close();
    assert!(owner.opening());
    release.send(()).unwrap();
    assert!(settle(&mut owner).is_empty());
    assert_eq!(fs::read(output).unwrap(), b"original archive");
}

fn quiet() -> Wake {
    Wake::new(|_| {})
}

fn data(name: &str) -> Arc<Catalog> {
    Arc::new(Catalog {
        entries: vec![RawEntry {
            name: name.into(),
            is_dir: false,
            size: Some(5),
            modified: None,
        }],
        ..Catalog::default()
    })
}

fn settle(state: &mut ArchiveState) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut notices = Vec::new();
    loop {
        notices.extend(state.poll());
        if !state.loading() && !state.opening() {
            return notices;
        }
        assert!(Instant::now() < deadline, "archive tasks didn't exit");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn replacing_catalogs_cancels_old_work_and_keeps_navigation_in_the_current_request() {
    let mut state = ArchiveState::default();
    let (release, blocked) = mpsc::channel();
    let (token, cancelled) = mpsc::channel();
    state
        .start_catalog("old.zip".into(), &quiet(), move |cancel| {
            token.send(cancel.clone()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(data("old.txt"))
        })
        .unwrap();
    let cancel = cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
    let old_id = state.catalog_task.as_ref().unwrap().generation();
    state
        .start_catalog("current.zip".into(), &quiet(), |_| {
            Ok(data("folder/file.txt"))
        })
        .unwrap();
    assert!(cancel.is_cancelled());
    assert_ne!(old_id, state.catalog_task.as_ref().unwrap().generation());
    release.send(()).unwrap();
    assert!(settle(&mut state).is_empty());
    assert_eq!(state.path(), Some(std::path::Path::new("current.zip")));
    assert!(state.error.is_none());
    state.enter("folder");
    assert_eq!(state.prefix(), "folder/");
    assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "file.txt");
    state.up();
    assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "folder");
    state.enter("folder");
    state
        .start_catalog("next.zip".into(), &quiet(), |_| Ok(data("next.txt")))
        .unwrap();
    assert!(state.prefix().is_empty() && state.catalog.is_none() && state.listing.is_none());
    settle(&mut state);
    assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "next.txt");
}

#[test]
fn queued_catalog_output_waits_for_actual_worker_exit() {
    let mut state = ArchiveState::default();
    let gate = Arc::new(Barrier::new(2));
    let worker_gate = gate.clone();
    let (queued, observed) = mpsc::channel();
    let wake = Wake::new(move |delay| {
        if delay.is_zero() {
            queued.send(()).unwrap();
            worker_gate.wait();
        }
    });
    state
        .start_catalog("source.zip".into(), &wake, |_| Ok(data("file.txt")))
        .unwrap();
    observed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(state.poll().is_empty());
    assert!(state.loading() && state.catalog.is_none());
    gate.wait();
    assert!(settle(&mut state).is_empty());
    assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "file.txt");
}

#[test]
fn catalog_io_panics_and_late_wake_failures_are_explicit() {
    for mode in 0..3 {
        let mut state = ArchiveState::default();
        let wake = Wake::new(move |delay| {
            if mode == 2 && delay.is_zero() {
                panic!("owned catalog wake failure");
            }
        });
        state
            .start_catalog("source.zip".into(), &wake, move |_| match mode {
                0 => Err("owned catalog read failure".into()),
                1 => panic!("owned catalog panic"),
                _ => Ok(data("queued.txt")),
            })
            .unwrap();
        assert!(settle(&mut state).is_empty());
        assert!(state.catalog.is_none() && state.listing.is_none());
        assert!(state.error.as_ref().unwrap().contains(match mode {
            0 => "owned catalog read failure",
            1 => "owned catalog panic",
            _ => "owned catalog wake failure",
        }));
    }
}

#[test]
fn closing_the_browser_keeps_accepted_opens_but_app_close_cancels_and_waits() {
    let mut state = ArchiveState::default();
    let (release, blocked) = mpsc::channel();
    let (token, cancelled) = mpsc::channel();
    state
        .start_open("file.txt".into(), &quiet(), move |cancel| {
            token.send(cancel.clone()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            if cancel.is_cancelled() {
                Err("owned open was cancelled".into())
            } else {
                Ok(())
            }
        })
        .unwrap();
    let cancel = cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
    state.close();
    assert!(state.opening() && !cancel.is_cancelled());
    state.block_openings();
    assert!(
        state
            .start_open("blocked.txt".into(), &quiet(), |_| panic!("must not start"))
            .is_err()
    );
    state.cancel_openings();
    assert!(cancel.is_cancelled() && state.opening());
    release.send(()).unwrap();
    let notices = settle(&mut state);
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("owned open was cancelled"))
    );
    state.keep_running();
    state
        .start_open("resumed.txt".into(), &quiet(), |_| Ok(()))
        .unwrap();
    assert!(settle(&mut state).is_empty());
}

#[test]
fn cancelling_an_owned_open_cleans_real_partial_output_before_releasing_busy() {
    let temp = Temp::new("archive-task-cancel");
    let archive = temp.0.join("notes.txt.gz");
    fs::write(&archive, gzip(&vec![7; 2 << 20])).unwrap();
    let parent = temp.0.join("open");
    fs::create_dir(&parent).unwrap();
    let worker_parent = parent.clone();
    let (partial, observed) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let launched = Arc::new(AtomicBool::new(false));
    let worker_launched = launched.clone();
    let mut state = ArchiveState::default();
    state
        .start_open("notes.txt".into(), &quiet(), move |cancel| {
            let signalled = Cell::new(false);
            crate::archive::extract_one(&archive, "notes.txt", &worker_parent, &|| {
                if !signalled.get()
                    && fs::read_dir(&worker_parent).unwrap().any(|entry| {
                        fs::metadata(entry.unwrap().path().join("notes.txt"))
                            .is_ok_and(|metadata| metadata.len() > 0)
                    })
                {
                    signalled.set(true);
                    partial.send(()).unwrap();
                    blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                !cancel.is_cancelled()
            })
            .and_then(|file| {
                file.open_with(|_| {
                    worker_launched.store(true, Ordering::SeqCst);
                    Ok(())
                })
            })
        })
        .unwrap();
    observed.recv_timeout(Duration::from_secs(5)).unwrap();
    state.cancel_openings();
    assert!(state.opening());
    release.send(()).unwrap();
    let notices = settle(&mut state);
    assert!(notices.iter().any(|notice| notice.contains("cancelled")));
    assert!(!launched.load(Ordering::SeqCst));
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
}

#[test]
fn accepted_handoff_receipts_survive_a_late_task_failure_without_reopening() {
    let temp = Temp::new("archive-task-late-wake");
    let archive = temp.0.join("notes.txt.gz");
    fs::write(&archive, gzip(b"archive bytes")).unwrap();
    let parent = temp.0.clone();
    let launches = Arc::new(AtomicUsize::new(0));
    let worker_launches = launches.clone();
    let (opened, observed) = mpsc::channel();
    let wake = Wake::new(|delay| {
        if delay.is_zero() {
            panic!("owned open wake failure");
        }
    });
    let mut state = ArchiveState::default();
    state
        .start_open("notes.txt".into(), &wake, move |_| {
            let file = crate::archive::extract_one(&archive, "notes.txt", &parent, &|| true)?;
            file.open_with(|path| {
                assert_eq!(fs::read(path).unwrap(), b"archive bytes");
                worker_launches.fetch_add(1, Ordering::SeqCst);
                opened.send(path.to_path_buf()).unwrap();
                Ok(())
            })
        })
        .unwrap();
    let path = observed.recv_timeout(Duration::from_secs(5)).unwrap();
    let notices = settle(&mut state);
    assert!(notices.iter().any(|notice| {
        notice.contains("was opened") && notice.contains("owned open wake failure")
    }));
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read(path).unwrap(), b"archive bytes");
}

#[test]
fn an_open_worker_panic_is_not_reported_as_a_confirmed_launch() {
    let mut state = ArchiveState::default();
    state
        .start_open("file.txt".into(), &quiet(), |_| panic!("owned open panic"))
        .unwrap();
    let notices = settle(&mut state);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("without a completion report"));
    assert!(notices[0].contains("owned open panic"));
    assert!(!notices[0].contains("was opened"));
}

#[test]
fn retired_catalog_panics_report_without_reopening_a_closed_browser() {
    let mut state = ArchiveState::default();
    let (release, blocked) = mpsc::channel();
    state
        .start_catalog("source.zip".into(), &quiet(), move |_| {
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            panic!("owned retired catalog panic");
        })
        .unwrap();
    state.close();
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let notices = state.poll();
        if !notices.is_empty() {
            assert!(
                notices
                    .iter()
                    .any(|notice| notice.contains("owned retired catalog panic"))
            );
            break;
        }
        assert!(Instant::now() < deadline, "retired archive error was lost");
        thread::sleep(Duration::from_millis(2));
    }
    assert!(!state.open && !state.loading());
    assert!(state.catalog.is_none() && state.error.is_none());
}
