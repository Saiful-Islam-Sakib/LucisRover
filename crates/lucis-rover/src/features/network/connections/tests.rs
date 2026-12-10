use super::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn request() -> ConnectionRequest {
    ConnectionRequest::Disconnect {
        letter: 'Z',
        remote: r"\\owned\original".into(),
        force: false,
    }
}

fn start(
    state: &mut NetworkState,
    request: ConnectionRequest,
    wake: &Wake,
    work: impl FnOnce(ConnectionRequest) -> Result<(), NetError> + Send + 'static,
) {
    state
        .start_connection_using(request, |request| {
            let frozen = request.clone();
            tasks::spawn(request.name(), wake, CancelToken::default(), move || {
                work(frozen)
            })
        })
        .unwrap();
}

fn finish(state: &mut NetworkState) -> ConnectionUpdate {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(update) = state.poll_connections() {
            assert!(!state.connections_running());
            return update;
        }
        assert!(Instant::now() < deadline, "Connection task did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn held_wake(fail: bool) -> (Wake, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let owner = thread::current().id();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(!fail, "late connection wake failure");
        }
    });
    (wake, ready_rx, release_tx)
}

#[test]
fn accepted_requests_freeze_native_targets_flags_and_disconnect_intent() {
    let units: Vec<_> = r"\\owned\".encode_utf16().chain([0xd800, 32, 46]).collect();
    let remote = PathBuf::from(OsString::from_wide(&units));
    let requests = [
        ConnectionRequest::SignIn {
            path: remote.join("folder"),
            remote,
        },
        ConnectionRequest::Map {
            letter: 'Z',
            remote: r"\\owned\original".into(),
            reconnect: true,
            other_credentials: true,
        },
        ConnectionRequest::Disconnect {
            letter: 'Z',
            remote: PathBuf::from(OsString::from_wide(&units)),
            force: true,
        },
    ];
    for mut draft in requests {
        let original = draft.clone();
        let mut state = NetworkState::default();
        let (seen_tx, seen_rx) = mpsc::channel();
        let (wake, ready, release) = held_wake(false);
        start(&mut state, draft.clone(), &wake, move |request| {
            seen_tx.send(request).unwrap();
            Ok(())
        });
        ready.recv_timeout(TIMEOUT).unwrap();
        draft = request();
        state.force = Some(('Y', r"\\owned\replacement".into(), "later draft".into()));
        assert_eq!(seen_rx.recv_timeout(TIMEOUT).unwrap(), original);
        assert!(state.connection_label().is_some() && state.poll_connections().is_none());
        release.send(()).unwrap();
        let update = finish(&mut state);
        assert_eq!(update.request, original);
        assert!(update.result.unwrap().is_ok() && !update.failed);
        assert_eq!(draft, request());
        assert!(state.poll_connections().is_none());
    }
}

#[test]
fn close_and_keep_running_retain_the_original_request_through_actual_exit() {
    let mut state = NetworkState::default();
    let (wake, ready, release) = held_wake(false);
    let (cancel_tx, cancel_rx) = mpsc::channel();
    state
        .start_connection_using(request(), |request| {
            let cancel = CancelToken::default();
            cancel_tx.send(cancel.clone()).unwrap();
            tasks::spawn(request.name(), &wake, cancel, || Ok(()))
        })
        .unwrap();
    let cancel = cancel_rx.recv_timeout(TIMEOUT).unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    state.block_connections();
    assert!(
        state
            .start_connection_using(request(), |_| panic!("Closing accepted another request"))
            .unwrap_err()
            .contains("Keep running")
    );
    assert!(!cancel.is_cancelled() && state.poll_connections().is_none());
    state.resume_connections();
    assert!(
        state
            .start_connection_using(request(), |_| panic!("An accepted request was replaced"))
            .unwrap_err()
            .contains("current network request")
    );
    assert!(state.connections_running() && !cancel.is_cancelled());
    release.send(()).unwrap();
    assert!(!finish(&mut state).failed);
    start(&mut state, request(), &Wake::new(|_| {}), |_| Ok(()));
    assert!(!finish(&mut state).failed);
}

#[test]
fn confirmed_success_and_native_failure_survive_independent_late_exit_errors() {
    for error in [None, Some((5, "native connection refused"))] {
        let mut state = NetworkState::default();
        let (wake, ready, release) = held_wake(true);
        start(&mut state, request(), &wake, move |_| {
            error.map_or(Ok(()), |(code, message)| {
                Err(NetError {
                    code,
                    message: message.into(),
                })
            })
        });
        ready.recv_timeout(TIMEOUT).unwrap();
        assert!(state.poll_connections().is_none());
        release.send(()).unwrap();
        let update = finish(&mut state);
        let result = update.result.unwrap();
        match error {
            None => assert!(result.is_ok()),
            Some((code, message)) => {
                let result = result.unwrap_err();
                assert_eq!(result.code, code);
                assert_eq!(result.message, message);
                assert!(state.connection_error().unwrap().contains(message));
            }
        }
        assert!(update.failed);
        assert!(
            update
                .notices
                .join("\n")
                .contains("late connection wake failure")
        );
        assert!(
            state
                .connection_error()
                .unwrap()
                .contains("late connection wake failure")
        );
        assert!(state.poll_connections().is_none());
    }
}

#[test]
fn a_spawn_failure_accepts_nothing_and_does_not_claim_unknown_effects() {
    let mut state = NetworkState::default();
    let error = state
        .start_connection_using(request(), |request| {
            Err(TaskError::Spawn {
                name: request.name().into(),
                error: std::io::Error::other("injected connection spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected connection spawn failure"));
    assert_eq!(state.connection_error(), Some(error.as_str()));
    assert!(!state.connections_running() && state.poll_connections().is_none());
    assert!(!error.contains("may have changed"));
    start(&mut state, request(), &Wake::new(|_| {}), |_| Ok(()));
    assert!(state.connection_error().is_none());
    assert!(!finish(&mut state).failed);
}

#[test]
fn a_missing_report_is_explicit_and_never_automatically_replayed() {
    let mut state = NetworkState::default();
    let (effect_tx, effect_rx) = mpsc::channel();
    start(&mut state, request(), &Wake::new(|_| {}), move |_| {
        effect_tx.send(()).unwrap();
        panic!("lost connection acknowledgment");
    });
    let update = finish(&mut state);
    assert!(update.result.is_none() && update.failed);
    let error = state.connection_error().unwrap();
    assert!(error.contains("lost connection acknowledgment") && error.contains("may have changed"));
    assert!(error.contains("will not be replayed automatically"));
    assert_eq!(effect_rx.try_iter().count(), 1);
    assert!(state.poll_connections().is_none() && !state.connections_running());
}

#[test]
fn native_cancellation_and_files_open_results_remain_distinct() {
    for (code, cancelled, failed) in [(1223, true, false), (2401, false, true)] {
        let mut state = NetworkState::default();
        start(&mut state, request(), &Wake::new(|_| {}), move |_| {
            Err(NetError {
                code,
                message: format!("injected native status {code}"),
            })
        });
        let update = finish(&mut state);
        let error = update.result.unwrap().unwrap_err();
        assert_eq!(error.cancelled(), cancelled);
        assert_eq!(network::files_open(&error), !cancelled);
        assert_eq!(update.failed, failed);
        assert_eq!(state.connection_error().is_some(), failed);
        assert!(update.notices.is_empty());
        assert!(state.force.is_none());
    }
}
