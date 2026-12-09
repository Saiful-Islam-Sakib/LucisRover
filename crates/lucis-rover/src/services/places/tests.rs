use super::*;
use std::{
    path::Path,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn sample(name: &str) -> Snapshot {
    Snapshot {
        quick: vec![(KnownFolder::Home, PathBuf::from(name))],
        drives: Vec::new(),
        wsl: Vec::new(),
        errors: Vec::new(),
    }
}

fn home(state: &Places) -> Option<&Path> {
    state
        .snapshot()
        .map(|snapshot| snapshot.quick[0].1.as_path())
}

fn finish(state: &mut Places) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(state.poll());
        if !state.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Locations worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacing_a_read_keeps_the_snapshot_until_only_the_new_snapshot_is_accepted() {
    let mut state = Places {
        snapshot: Some(sample("kept")),
        ..Places::default()
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let blocked_wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    state
        .refresh_using(&blocked_wake, |_| Some(sample("obsolete")))
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    let wake = Wake::new(|_| {});
    state.refresh_using(&wake, |_| Some(sample("new"))).unwrap();
    assert!(state.poll().is_empty());
    assert_eq!(home(&state), Some(Path::new("kept")));
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    assert_eq!(home(&state), Some(Path::new("new")));
    assert!(state.error().is_none());
}

#[test]
fn late_failures_retain_prior_snapshot_until_explicit_retry() {
    for with_snapshot in [false, true] {
        let mut state = Places {
            snapshot: with_snapshot.then(|| sample("kept")),
            ..Places::default()
        };
        let expected = with_snapshot.then(|| Path::new("kept"));
        let owner = thread::current().id();
        let failed_wake = Wake::new(move |_| {
            assert_eq!(thread::current().id(), owner, "late locations wake failed");
        });
        state
            .refresh_using(&failed_wake, |_| Some(sample("unaccepted")))
            .unwrap();
        let notices = finish(&mut state);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("late locations wake failed"));
        assert_eq!(home(&state), expected);
        assert!(state.error().is_some());
        assert!(state.poll().is_empty() && !state.query.is_busy());
        let wake = Wake::new(|_| {});
        state
            .refresh_using(&wake, |_| Some(sample("recovered")))
            .unwrap();
        assert_eq!(home(&state), expected);
        assert!(finish(&mut state).is_empty());
        assert_eq!(home(&state), Some(Path::new("recovered")));
        assert!(state.error().is_none());
    }
}

#[test]
fn missing_snapshot_finishes_with_an_explicit_failure_instead_of_loading_forever() {
    let mut state = Places::default();
    let wake = Wake::new(|_| {});
    state.refresh_using(&wake, |_| None).unwrap();
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("stopped without a result"));
    assert!(state.snapshot().is_none() && state.error().is_some());
}

#[test]
fn partial_discovery_keeps_usable_rows_and_persistent_diagnostics_until_successful_retry() {
    let mut state = Places {
        snapshot: Some(sample("old")),
        ..Places::default()
    };
    let wake = Wake::new(|_| {});
    state
        .refresh_using(&wake, |_| {
            let mut snapshot = sample("readable");
            snapshot.wsl.push(PathBuf::from(r"\\wsl.localhost\Ubuntu"));
            snapshot.errors = vec![
                "drive access denied".into(),
                "partial WSL enumeration".into(),
            ];
            Some(snapshot)
        })
        .unwrap();
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1);
    assert_eq!(home(&state), Some(Path::new("readable")));
    assert_eq!(
        state.snapshot().unwrap().wsl,
        [Path::new(r"\\wsl.localhost\Ubuntu")]
    );
    let error = state.error().unwrap();
    assert!(error.contains("drive access denied") && error.contains("partial WSL enumeration"));
    assert!(state.poll().is_empty());
    assert!(state.error().is_some());
    state
        .refresh_using(&wake, |_| Some(sample("recovered")))
        .unwrap();
    assert!(finish(&mut state).is_empty());
    assert_eq!(home(&state), Some(Path::new("recovered")));
    assert!(state.error().is_none());
}
