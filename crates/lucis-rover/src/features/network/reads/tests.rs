use super::*;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn computer(host: &str) -> Computer {
    Computer {
        name: host.into(),
        path: lucis_rover_core::path::server_path(host),
    }
}

fn share(name: &str) -> Share {
    Share {
        name: name.into(),
        remark: String::new(),
        path: std::path::PathBuf::from(format!(r"\\owned\{name}")),
        hidden: false,
    }
}

fn report<T>(items: Vec<T>) -> ReadReport<T> {
    ReadReport {
        items,
        ..Default::default()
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
            assert!(!fail, "late network wake failure");
        }
    });
    (wake, ready_rx, release_tx)
}

fn held_scan(state: &mut NetworkState, fail: bool) -> (Sender<()>, CancelToken) {
    let (wake, ready, release) = held_wake(fail);
    let (control_tx, control_rx) = mpsc::channel();
    state
        .scan_using(&wake, move |cancel, tx, _| {
            control_tx.send(cancel.clone()).unwrap();
            tx.send(computer("obsolete")).unwrap();
            report(vec![computer("obsolete")])
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    (release, control_rx.recv_timeout(TIMEOUT).unwrap())
}

fn held_share(state: &mut NetworkState, server: &str) -> (Sender<()>, CancelToken) {
    let (wake, ready, release) = held_wake(false);
    let (control_tx, control_rx) = mpsc::channel();
    state
        .shares_using(server.into(), &wake, move |cancel| {
            control_tx.send(cancel.clone()).unwrap();
            report(vec![share("obsolete")])
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    (release, control_rx.recv_timeout(TIMEOUT).unwrap())
}

fn finish(state: &mut NetworkState) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    while state.reads_running() {
        notices.extend(state.poll_reads());
        assert!(Instant::now() < deadline, "Network reads did not exit");
        thread::sleep(Duration::from_millis(1));
    }
    notices
}

#[test]
fn bounded_streams_keep_terminal_data_domain_errors_and_actual_exit_failures() {
    let mut state = NetworkState::default();
    let (wake, ready, release) = held_wake(true);
    state
        .scan_using(&wake, |_, tx, _| {
            let items: Vec<_> = (0..100).map(|i| computer(&format!("owned-{i}"))).collect();
            for item in &items {
                match tx.try_send(item.clone()) {
                    Ok(()) | Err(TrySendError::Full(_)) => {}
                    Err(error) => panic!("stream disconnected: {error}"),
                }
            }
            ReadReport {
                items,
                error: Some(NetError {
                    code: 53,
                    message: "partial native discovery".into(),
                }),
                cancelled: false,
            }
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(state.poll_reads().is_empty());
    assert!(state.scanning && state.reads_running());
    assert_eq!(state.computers.as_ref().unwrap().len(), STREAM_CAPACITY);
    release.send(()).unwrap();
    let notices = finish(&mut state).join("\n");
    assert!(!state.scanning && state.computers.as_ref().unwrap().len() == 100);
    let error = state.discovery_error.as_ref().unwrap();
    assert!(
        error.contains("partial native discovery") && error.contains("late network wake failure")
    );
    assert!(
        notices.contains("partial native discovery")
            && notices.contains("late network wake failure")
    );
    assert!(state.poll_reads().is_empty());
}

#[test]
fn discovery_replacement_drops_old_streams_and_coalesces_until_actual_exit() {
    let mut state = NetworkState::default();
    let (release, cancel) = held_scan(&mut state, true);
    let skipped = Arc::new(AtomicBool::new(false));
    let flag = skipped.clone();
    state
        .scan_using(&Wake::new(|_| {}), move |_, _, _| {
            flag.store(true, Ordering::Release);
            report(vec![computer("skipped")])
        })
        .unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let flag = started.clone();
    state
        .scan_using(&Wake::new(|_| {}), move |cancel, tx, _| {
            assert!(!cancel.is_cancelled());
            flag.store(true, Ordering::Release);
            tx.send(computer("latest")).unwrap();
            report(vec![computer("latest")])
        })
        .unwrap();
    assert!(cancel.is_cancelled());
    assert!(state.poll_reads().is_empty() && state.computers.is_none());
    assert!(!skipped.load(Ordering::Acquire) && !started.load(Ordering::Acquire));
    release.send(()).unwrap();
    let notices = finish(&mut state).join("\n");
    let computers = state.computers.as_ref().unwrap();
    assert_eq!(computers.len(), 1);
    assert_eq!(computers[0].name, "latest");
    assert!(!skipped.load(Ordering::Acquire) && started.load(Ordering::Acquire));
    assert!(
        notices.contains("retired network discovery")
            && notices.contains("late network wake failure")
    );
    assert!(state.discovery_error.is_none());
}

#[test]
fn cancelled_share_threads_keep_the_live_budget_and_only_latest_visible_work_runs() {
    let mut state = NetworkState::default();
    let (release_a, cancel_a) = held_share(&mut state, "a");
    let (release_b, cancel_b) = held_share(&mut state, "b");
    state.keep_share_targets(&HashSet::from(["c".into(), "d".into()]));
    assert!(cancel_a.is_cancelled() && cancel_b.is_cancelled());
    let skipped = Arc::new(AtomicBool::new(false));
    let flag = skipped.clone();
    state
        .shares_using("c".into(), &Wake::new(|_| {}), move |_| {
            flag.store(true, Ordering::Release);
            report(vec![share("skipped")])
        })
        .unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let flag = started.clone();
    state
        .shares_using("c".into(), &Wake::new(|_| {}), move |_| {
            flag.store(true, Ordering::Release);
            report(vec![share("latest-c")])
        })
        .unwrap();
    state
        .shares_using("d".into(), &Wake::new(|_| {}), |_| report(vec![share("d")]))
        .unwrap();
    assert!(
        state
            .shares_using("overflow".into(), &Wake::new(|_| {}), |_| {
                panic!("overflow share work ran")
            })
            .unwrap_err()
            .contains("busy")
    );
    assert!(matches!(state.servers["overflow"], ServerState::Failed(_)));
    assert_eq!(state.reads.shares.len(), SHARE_READS);
    assert_eq!(state.reads.queued.len(), SHARE_READS);
    assert!(state.poll_reads().is_empty());
    assert!(!started.load(Ordering::Acquire));
    release_a.send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !matches!(state.servers.get("d"), Some(ServerState::Ready(..))) {
        assert!(state.poll_reads().is_empty());
        assert!(state.reads.shares.len() <= SHARE_READS);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(state.reads_running() && !skipped.load(Ordering::Acquire));
    assert!(started.load(Ordering::Acquire));
    let ServerState::Ready(c, None) = &state.servers["c"] else {
        panic!("latest c not applied")
    };
    assert_eq!(c[0].name, "latest-c");
    assert!(!state.servers.contains_key("a") && !state.servers.contains_key("b"));
    release_b.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
}

#[test]
fn same_server_refresh_preserves_cached_rows_rejects_old_data_and_retains_both_errors() {
    let mut state = NetworkState::default();
    state.shares_loaded("a".into(), report(vec![share("cached")]));
    let (release, cancel) = held_share(&mut state, "a");
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        assert_eq!(thread::current().id(), owner, "late share wake failure");
    });
    state
        .shares_using("A".into(), &wake, |_| ReadReport {
            items: vec![share("current")],
            error: Some(NetError {
                code: 5,
                message: "partial share page".into(),
            }),
            cancelled: false,
        })
        .unwrap();
    assert!(cancel.is_cancelled());
    assert!(
        matches!(&state.servers["a"], ServerState::Ready(rows, None) if rows[0].name == "cached")
    );
    assert!(state.poll_reads().is_empty() && state.shares_loading("a"));
    release.send(()).unwrap();
    let notices = finish(&mut state).join("\n");
    let ServerState::Ready(rows, Some(error)) = &state.servers["a"] else {
        panic!("partial share report was lost")
    };
    assert_eq!(
        rows.iter()
            .map(|share| share.name.as_str())
            .collect::<Vec<_>>(),
        ["cached", "current"]
    );
    assert!(error.needs_sign_in());
    assert!(
        error.message.contains("partial share page")
            && error.message.contains("late share wake failure")
    );
    assert!(notices.contains("partial share page") && notices.contains("late share wake failure"));
    state
        .shares_using("a".into(), &Wake::new(|_| {}), |_| ReadReport::default())
        .unwrap();
    assert!(finish(&mut state).is_empty());
    assert!(matches!(&state.servers["a"], ServerState::Ready(rows, None) if rows.is_empty()));
}

#[test]
fn worker_panics_keep_streamed_rows_and_finish_with_explicit_retryable_failures() {
    let mut state = NetworkState::default();
    state
        .scan_using(&Wake::new(|_| {}), |_, tx, _| {
            tx.send(computer("before-panic")).unwrap();
            panic!("discovery provider failed")
        })
        .unwrap();
    state
        .shares_using("a".into(), &Wake::new(|_| {}), |_| {
            panic!("share provider failed")
        })
        .unwrap();
    let notices = finish(&mut state).join("\n");
    assert!(!state.scanning && state.computers.as_ref().unwrap().len() == 1);
    assert!(
        state
            .discovery_error
            .as_ref()
            .unwrap()
            .contains("discovery provider failed")
    );
    assert!(
        matches!(&state.servers["a"], ServerState::Failed(error) if error.message.contains("share provider failed"))
    );
    assert!(notices.contains("network-discovery") && notices.contains("network-shares"));
    state
        .scan_using(&Wake::new(|_| {}), |_, _, _| {
            report(vec![computer("after-retry")])
        })
        .unwrap();
    state
        .shares_using("a".into(), &Wake::new(|_| {}), |_| {
            report(vec![share("recovered")])
        })
        .unwrap();
    assert!(finish(&mut state).is_empty());
    assert!(state.discovery_error.is_none() && state.computers.as_ref().unwrap().len() == 2);
    assert!(
        matches!(&state.servers["a"], ServerState::Ready(rows, None) if rows[0].name == "recovered")
    );
}

#[test]
fn close_and_keep_running_retain_original_exit_bounds_without_replaying_queued_reads() {
    let mut state = NetworkState::default();
    let (release_discovery, cancel_discovery) = held_scan(&mut state, false);
    let (release_a, cancel_a) = held_share(&mut state, "a");
    let (release_b, cancel_b) = held_share(&mut state, "b");
    state
        .shares_using("c".into(), &Wake::new(|_| {}), |_| {
            panic!("abandoned queued read ran")
        })
        .unwrap();
    state.close_reads();
    state.close_reads();
    assert!(cancel_discovery.is_cancelled() && cancel_a.is_cancelled() && cancel_b.is_cancelled());
    assert!(state.reads_running() && state.reads_closing());
    assert!(
        state
            .scan_using(&Wake::new(|_| {}), |_, _, _| panic!("closing scan ran"))
            .is_err()
    );
    assert!(
        state
            .shares_using("c".into(), &Wake::new(|_| {}), |_| panic!(
                "closing shares ran"
            ))
            .is_err()
    );
    let (discovery, servers) = state.resume_reads();
    assert!(discovery && servers == HashSet::from(["a".into(), "b".into(), "c".into()]));
    assert_eq!(state.resume_reads(), (false, HashSet::new()));
    state.keep_share_targets(&HashSet::from(["c".into()]));
    state
        .scan_using(&Wake::new(|_| {}), |_, _, _| {
            report(vec![computer("fresh")])
        })
        .unwrap();
    state
        .shares_using("c".into(), &Wake::new(|_| {}), |_| {
            report(vec![share("fresh")])
        })
        .unwrap();
    assert!(state.poll_reads().is_empty());
    assert!(state.computers.is_none() && state.scanning && state.reads_running());
    release_discovery.send(()).unwrap();
    release_a.send(()).unwrap();
    release_b.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    assert_eq!(state.computers.as_ref().unwrap()[0].name, "fresh");
    assert!(
        matches!(&state.servers["c"], ServerState::Ready(rows, None) if rows[0].name == "fresh")
    );
    assert!(!state.servers.contains_key("a") && !state.servers.contains_key("b"));
}
