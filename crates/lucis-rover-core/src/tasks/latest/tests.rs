use super::*;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn blocked(query: &mut LatestQuery<u8>, fail_wake: bool) -> (Sender<()>, CancelToken) {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (control_tx, control_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(!fail_wake, "retired query wake failed");
        }
    });
    query
        .request("old-query", &wake, move |cancel| {
            control_tx.send(cancel.clone()).unwrap();
            1
        })
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    (release_tx, control_rx.recv_timeout(TIMEOUT).unwrap())
}

fn finish(query: &mut LatestQuery<u8>) -> Vec<QueryUpdate<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    let mut updates = Vec::new();
    while query.is_busy() {
        let update = query.poll();
        if update.value.is_some() || update.retired_error.is_some() {
            updates.push(update);
        }
        assert!(Instant::now() < deadline, "Latest query did not exit");
        thread::sleep(Duration::from_millis(1));
    }
    updates
}

#[test]
fn replacements_wait_for_actual_exit_and_only_the_latest_work_runs() {
    let mut query = LatestQuery::default();
    let (release, cancel) = blocked(&mut query, false);
    let replaced = Arc::new(AtomicBool::new(false));
    let latest = Arc::new(AtomicBool::new(false));
    let flag = replaced.clone();
    let wake = Wake::new(|_| {});
    query
        .request("replaced-query", &wake, move |_| {
            flag.store(true, Ordering::Release);
            2
        })
        .unwrap();
    let flag = latest.clone();
    query
        .request("latest-query", &wake, move |_| {
            flag.store(true, Ordering::Release);
            3
        })
        .unwrap();
    assert!(cancel.is_cancelled());
    let update = query.poll();
    assert!(update.value.is_none() && update.retired_error.is_none());
    assert!(!replaced.load(Ordering::Acquire) && !latest.load(Ordering::Acquire));
    release.send(()).unwrap();
    let updates = finish(&mut query);
    assert_eq!(updates.len(), 1);
    assert_eq!(*updates[0].value.as_ref().unwrap().as_ref().unwrap(), 3);
    assert!(updates[0].retired_error.is_none());
    assert!(!replaced.load(Ordering::Acquire) && latest.load(Ordering::Acquire));
}

#[test]
fn cancelling_retains_exit_ownership_but_cannot_deliver_the_old_value() {
    let mut query = LatestQuery::default();
    let (release, cancel) = blocked(&mut query, false);
    query.cancel();
    assert!(cancel.is_cancelled() && query.is_busy());
    assert!(query.poll().value.is_none());
    release.send(()).unwrap();
    assert!(finish(&mut query).is_empty());
    query
        .request("reopened-query", &Wake::new(|_| {}), |cancel| {
            assert!(!cancel.is_cancelled());
            9
        })
        .unwrap();
    let updates = finish(&mut query);
    assert_eq!(updates.len(), 1);
    assert_eq!(*updates[0].value.as_ref().unwrap().as_ref().unwrap(), 9);
}

#[test]
fn retired_failure_and_deferred_spawn_failure_both_survive_without_auto_retry() {
    let mut query = LatestQuery::default();
    let (release, _) = blocked(&mut query, true);
    let executed = Arc::new(AtomicBool::new(false));
    let flag = executed.clone();
    let wake = Wake::new(|_| {});
    query
        .request("", &wake, move |_| {
            flag.store(true, Ordering::Release);
            2
        })
        .unwrap();
    release.send(()).unwrap();
    let updates = finish(&mut query);
    assert_eq!(updates.len(), 1);
    assert!(
        updates[0]
            .retired_error
            .as_ref()
            .unwrap()
            .to_string()
            .contains("retired query wake failed")
    );
    assert!(matches!(
        updates[0].value,
        Some(Err(TaskError::Spawn { .. }))
    ));
    assert!(!executed.load(Ordering::Acquire));
    let update = query.poll();
    assert!(update.value.is_none() && update.retired_error.is_none());
    assert!(query.request("", &wake, |_| 4).is_err());
    assert!(!query.is_busy() && query.poll().value.is_none());
}
