use super::*;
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
    assert!(!state.is_open() && state.query.is_busy());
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
    assert!(!state.is_open() && state.poll().is_empty());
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
