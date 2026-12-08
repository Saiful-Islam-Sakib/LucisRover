use super::*;
use lucis_rover_plugins as mp;
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicUsize, mpsc::Sender},
    thread,
    time::{Instant, UNIX_EPOCH},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn column() -> ColRef {
    let manifest = mp::Manifest::parse(
        "id = 'owned'\nname = 'Owned'\nwasm = 'owned.wasm'\n[[column]]\nid = 'value'\ntitle = 'Value'\nmax_bytes = 3",
    ).unwrap();
    let wasm = mp::WasmModule::new(
        br#"(module
        (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) i32.const 1024)
        (func (export "column") (param i32 i32 i32 i32 i32 i32) (result i64)
            local.get 4 i64.extend_i32_u i64.const 32 i64.shl
            local.get 5 i64.extend_i32_u i64.or))"#,
    )
    .unwrap();
    ColRef {
        plugins: super::super::Snapshot::new(vec![mp::Plugin {
            dir: PathBuf::from(r"C:\owned\plugin"),
            manifest: Some(manifest),
            wasm: Some(wasm),
            error: None,
        }]),
        p: 0,
        c: 0,
        key: "owned.value".into(),
        title: "Value".into(),
        width: 110.0,
        right: false,
    }
}

fn entry(name: &str) -> Entry {
    Entry {
        name: name.into(),
        display_name: name.into(),
        sort_name: name.to_lowercase(),
        extension: "txt".into(),
        path: Path::new(r"C:\owned").join(name),
        is_dir: false,
        is_link: false,
        hidden: false,
        system: false,
        readonly: false,
        encrypted: false,
        compressed: false,
        size: Some(3),
        modified: Some(UNIX_EPOCH),
    }
}

fn held_wake(fail: bool) -> (Wake, Receiver<()>, Sender<()>) {
    let owner = thread::current().id();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(!fail, "late plugin column wake failure");
        }
    });
    (wake, ready_rx, release_tx)
}

fn finish(cache: &mut ColumnCache, col: &ColRef, entries: &[Entry]) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    while cache.is_busy() {
        for entry in entries {
            cache.value(col, entry);
        }
        notices.extend(cache.begin_frame());
        assert!(
            Instant::now() < deadline,
            "Plugin column worker did not exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
    notices
}

#[test]
fn native_prefixes_and_missing_files_are_distinct_from_empty_success() {
    let root = std::env::temp_dir().join(format!(
        "lucis-plugin-columns-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let units: Vec<_> = "native-"
        .encode_utf16()
        .chain([0xd800])
        .chain(".txt".encode_utf16())
        .collect();
    let path = root.join(OsString::from_wide(&units));
    fs::write(&path, b"abc-more-than-prefix").unwrap();
    let present = Entry::from_path(&path).unwrap();
    let mut absent = present.clone();
    absent.path = root.join("missing.txt");
    let col = column();
    let mut cache = ColumnCache::default();
    cache.value(&col, &present);
    cache.value(&col, &absent);
    assert!(cache.end_frame(&Wake::new(|_| {})).is_empty());
    let notices = finish(&mut cache, &col, &[present.clone(), absent.clone()]);
    assert_eq!(
        cache.value(&col, &present).unwrap().unwrap().as_ref(),
        "abc"
    );
    let error = cache.value(&col, &absent).unwrap().unwrap_err();
    assert!(error.contains("missing.txt") && error.contains("Refresh to retry"));
    assert!(notices.join("\n").contains("missing.txt"));
    assert_eq!(fs::read(&path).unwrap(), b"abc-more-than-prefix");
    fs::remove_file(path).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn same_key_invalidation_rejects_old_data_and_retains_late_retired_failures() {
    let col = column();
    let e = entry("same.txt");
    let mut cache = ColumnCache::default();
    let (wake, ready, release) = held_wake(true);
    cache.value(&col, &e);
    cache.end_frame_using(&wake, |_, _| Ok(Some("obsolete".into())));
    ready.recv_timeout(TIMEOUT).unwrap();
    cache.clear();
    assert!(cache.value(&col, &e).is_none());
    assert!(cache.begin_frame().is_empty() && cache.is_busy());
    let started = Arc::new(AtomicBool::new(false));
    let worker_started = started.clone();
    cache.value(&col, &e);
    cache.end_frame_using(&Wake::new(|_| {}), move |_, _| {
        worker_started.store(true, Ordering::Release);
        Ok(Some("too early".into()))
    });
    assert!(!started.load(Ordering::Acquire));
    release.send(()).unwrap();
    let notices = finish(&mut cache, &col, std::slice::from_ref(&e)).join("\n");
    assert!(notices.contains("retired") && notices.contains("late plugin column wake failure"));
    assert!(cache.failure.is_none() && cache.value(&col, &e).is_none());
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| Ok(Some("current".into())));
    assert!(finish(&mut cache, &col, std::slice::from_ref(&e)).is_empty());
    assert_eq!(cache.value(&col, &e).unwrap().unwrap().as_ref(), "current");
}

#[test]
fn close_keep_running_and_queue_pressure_cannot_bypass_actual_exit() {
    let col = column();
    let old = entry("old.txt");
    let mut cache = ColumnCache::default();
    let (wake, ready, release) = held_wake(false);
    cache.value(&col, &old);
    cache.end_frame_using(&wake, |_, _| Ok(Some("old".into())));
    ready.recv_timeout(TIMEOUT).unwrap();
    cache.close();
    assert!(cache.value(&col, &old).is_none());
    assert!(cache.queued.is_empty() && cache.is_busy());
    cache.keep_running();
    let entries: Vec<_> = (0..QUEUE_MAX + 10)
        .map(|i| entry(&format!("queued-{i}.txt")))
        .collect();
    for e in &entries {
        cache.value(&col, e);
    }
    assert!(cache.queued.len() <= QUEUE_MAX);
    assert!(
        !cache
            .cache
            .contains_key(&(col.key.clone(), entries[0].path.clone()))
    );
    assert!(
        cache
            .cache
            .contains_key(&(col.key.clone(), entries.last().unwrap().path.clone()))
    );
    let starts = Arc::new(AtomicUsize::new(0));
    let worker_starts = starts.clone();
    cache.end_frame_using(&Wake::new(|_| {}), move |_, _| {
        worker_starts.fetch_add(1, Ordering::Relaxed);
        Ok(Some("must wait".into()))
    });
    assert_eq!(starts.load(Ordering::Relaxed), 0);
    cache.close();
    release.send(()).unwrap();
    assert!(finish(&mut cache, &col, &[]).is_empty());
    assert!(cache.cache.is_empty());
    cache.keep_running();
    cache.value(&col, &old);
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| Ok(Some("resumed".into())));
    assert!(finish(&mut cache, &col, std::slice::from_ref(&old)).is_empty());
    assert_eq!(
        cache.value(&col, &old).unwrap().unwrap().as_ref(),
        "resumed"
    );
}

#[test]
fn partial_cells_survive_worker_and_late_exit_failure_without_a_retry_loop() {
    let col = column();
    let rows = [entry("unreported.txt"), entry("confirmed.txt")];
    let mut cache = ColumnCache::default();
    for row in &rows {
        cache.value(&col, row);
    }
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        assert_eq!(thread::current().id(), owner, "late plugin exit panic");
    });
    let mut calls = 0;
    cache.end_frame_using(&wake, move |_, _| {
        calls += 1;
        if calls == 2 {
            panic!("column computation panic");
        }
        Ok(Some("confirmed".into()))
    });
    let notices = finish(&mut cache, &col, &rows).join("\n");
    assert!(
        notices.contains("column computation panic") && notices.contains("late plugin exit panic")
    );
    assert_eq!(
        cache.value(&col, &rows[1]).unwrap().unwrap().as_ref(),
        "confirmed"
    );
    assert!(cache.value(&col, &rows[0]).unwrap().is_err());
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| {
        panic!("A failed cell was replayed")
    });
    assert!(!cache.is_busy());
    let mut changes = Changes::default();
    changes.include(Path::new(r"C:\owned"));
    cache.invalidate_related(&changes);
    for row in &rows {
        cache.value(&col, row);
    }
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| Ok(Some("recovered".into())));
    assert!(finish(&mut cache, &col, &rows).is_empty());
    assert_eq!(
        cache.value(&col, &rows[0]).unwrap().unwrap().as_ref(),
        "recovered"
    );
}

#[test]
fn related_listing_revisions_retry_errors_without_discarding_other_panes() {
    let col = column();
    let mut left = entry("left.txt");
    left.path = PathBuf::from(r"C:\left\same.txt");
    let mut right = entry("right.txt");
    right.path = PathBuf::from(r"C:\right\same.txt");
    let panes = |generation| {
        [
            PaneListing {
                tab: 1,
                generation,
                path: PathBuf::from(r"C:\left"),
            },
            PaneListing {
                tab: 2,
                generation: 1,
                path: PathBuf::from(r"C:\right"),
            },
        ]
    };
    let mut cache = ColumnCache::default();
    cache.observe(&panes(1));
    cache.value(&col, &left);
    cache.value(&col, &right);
    cache.end_frame_using(&Wake::new(|_| {}), |job, _| {
        if job.key.1.starts_with(r"C:\left") {
            Err("injected read failure".into())
        } else {
            Ok(Some("right unchanged".into()))
        }
    });
    finish(&mut cache, &col, &[left.clone(), right.clone()]);
    assert!(cache.value(&col, &left).unwrap().is_err());
    cache.observe(&panes(1));
    assert!(cache.value(&col, &left).unwrap().is_err());
    cache.observe(&panes(2));
    assert!(cache.value(&col, &left).is_none());
    assert_eq!(
        cache.value(&col, &right).unwrap().unwrap().as_ref(),
        "right unchanged"
    );
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| Ok(Some("left refreshed".into())));
    assert!(finish(&mut cache, &col, &[left.clone(), right.clone()]).is_empty());
    assert_eq!(
        cache.value(&col, &left).unwrap().unwrap().as_ref(),
        "left refreshed"
    );
}

#[test]
fn large_column_values_evict_old_snapshots_without_exceeding_retained_string_budget() {
    let col = column();
    let mut cache = ColumnCache::default();
    let rows: Vec<_> = (0..17).map(|i| entry(&format!("value-{i}.txt"))).collect();
    for row in &rows {
        cache.value(&col, row);
    }
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| {
        Ok(Some("x".repeat(4 * 1024 * 1024)))
    });
    assert!(finish(&mut cache, &col, &rows).is_empty());
    assert_eq!(
        cache.value(&col, &rows[1]).unwrap().unwrap().len(),
        4 * 1024 * 1024
    );
    cache.value(&col, &rows[0]);
    cache.end_frame_using(&Wake::new(|_| {}), |_, _| {
        Ok(Some("y".repeat(4 * 1024 * 1024)))
    });
    assert!(finish(&mut cache, &col, std::slice::from_ref(&rows[0])).is_empty());
    assert!(cache.bytes <= CACHE_BYTES);
    assert!(
        !cache
            .cache
            .contains_key(&(col.key.clone(), rows[1].path.clone()))
    );
    assert!(
        cache
            .value(&col, &rows[0])
            .unwrap()
            .unwrap()
            .starts_with('y')
    );
}
