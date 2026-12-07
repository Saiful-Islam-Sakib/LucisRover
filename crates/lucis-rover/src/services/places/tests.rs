use super::*;
use std::{
    io,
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
        notices.extend(state.poll_using(|| panic!("Unexpected automatic locations restart")));
        if state.task.is_none() && !state.pending {
            return notices;
        }
        assert!(Instant::now() < deadline, "Locations worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacement_coalesces_until_actual_exit_and_cannot_apply_obsolete_output() {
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
    let cancel = CancelToken::default();
    let control = cancel.clone();
    state
        .refresh_using(|| {
            tasks::spawn("places", &blocked_wake, cancel, || Some(sample("obsolete")))
        })
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    let old = state.task.as_ref().unwrap().generation();
    for _ in 0..3 {
        state
            .refresh_using(|| panic!("A replacement started before actual exit"))
            .unwrap();
    }
    assert!(control.is_cancelled());
    assert!(
        state
            .poll_using(|| panic!("A replacement started during the old wake"))
            .is_empty()
    );
    assert_eq!(state.task.as_ref().unwrap().generation(), old);
    assert_eq!(home(&state), Some(Path::new("kept")));
    let (new_tx, new_rx) = mpsc::channel();
    let mut new_rx = Some(new_rx);
    let mut starts = 0;
    let wake = Wake::new(|_| {});
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while state.task.as_ref().unwrap().generation() == old {
        assert!(
            state
                .poll_using(|| {
                    starts += 1;
                    let release = new_rx.take().unwrap();
                    tasks::spawn("places", &wake, CancelToken::default(), move || {
                        release.recv_timeout(TIMEOUT).unwrap();
                        Some(sample("new"))
                    })
                })
                .is_empty()
        );
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(starts, 1);
    assert_eq!(home(&state), Some(Path::new("kept")));
    new_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    assert_eq!(home(&state), Some(Path::new("new")));
    assert!(state.error().is_none());
}

#[test]
fn spawn_and_late_failures_retain_prior_snapshot_until_explicit_retry() {
    for with_snapshot in [false, true] {
        let mut state = Places {
            snapshot: with_snapshot.then(|| sample("kept")),
            ..Places::default()
        };
        let expected = with_snapshot.then(|| Path::new("kept"));
        let error = state
            .refresh_using(|| {
                Err(TaskError::Spawn {
                    name: "places".into(),
                    error: io::Error::other("injected locations spawn failure"),
                })
            })
            .unwrap_err();
        assert!(error.contains("injected locations spawn failure"));
        assert_eq!(home(&state), expected);
        assert!(state.error().is_some() && state.task.is_none());
        assert!(
            state
                .poll_using(|| panic!("A failed request restarted automatically"))
                .is_empty()
        );
        let owner = thread::current().id();
        let failed_wake = Wake::new(move |_| {
            assert_eq!(thread::current().id(), owner, "late locations wake failed");
        });
        state
            .refresh_using(|| {
                tasks::spawn("places", &failed_wake, CancelToken::default(), || {
                    Some(sample("unaccepted"))
                })
            })
            .unwrap();
        let notices = finish(&mut state);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("late locations wake failed"));
        assert_eq!(home(&state), expected);
        assert!(state.error().is_some());
        assert!(
            state
                .poll_using(|| panic!("A failed request restarted automatically"))
                .is_empty()
        );
        let wake = Wake::new(|_| {});
        state
            .refresh_using(|| {
                tasks::spawn("places", &wake, CancelToken::default(), || {
                    Some(sample("recovered"))
                })
            })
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
    state
        .refresh_using(|| tasks::spawn("places", &wake, CancelToken::default(), || None))
        .unwrap();
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("stopped without a result"));
    assert!(state.snapshot().is_none() && state.error().is_some());
}
