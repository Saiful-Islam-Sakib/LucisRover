use super::super::tests::{Fixture, TIMEOUT, finish_discovery, held_wake};
use super::*;
use std::sync::mpsc;

#[test]
fn replacements_wait_for_actual_exit_and_reject_old_catalogs_without_losing_late_errors() {
    let old = Fixture::new();
    old.plugin("old");
    let latest = Fixture::new();
    latest.plugin("latest");
    let mut state = PluginState::default();
    let (wake, ready, release) = held_wake(true);
    let (cancel_tx, cancel_rx) = mpsc::channel();
    let root = old.0.clone();
    state
        .scan_using(
            Request {
                root: root.clone(),
                notify: false,
            },
            &wake,
            move |cancel| {
                cancel_tx.send(cancel.clone()).unwrap();
                mp::scan(&root)
            },
        )
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    state
        .scan_using(
            Request {
                root: latest.0.clone(),
                notify: true,
            },
            &Wake::new(|_| {}),
            |_| panic!("A superseded pending plugin scan ran"),
        )
        .unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let root = latest.0.clone();
    state
        .scan_using(
            Request {
                root: root.clone(),
                notify: true,
            },
            &Wake::new(|_| {}),
            move |cancel| {
                started_tx.send(()).unwrap();
                mp::scan_cancellable(&root, || cancel.is_cancelled())
            },
        )
        .unwrap();
    assert!(cancel_rx.recv_timeout(TIMEOUT).unwrap().is_cancelled());
    assert!(started_rx.try_recv().is_err());
    assert!(!state.poll_discovery().changed && state.all.is_empty());
    release.send(()).unwrap();
    let notices = finish_discovery(&mut state);
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(
        state.all.iter().map(mp::Plugin::id).collect::<Vec<_>>(),
        ["latest"]
    );
    state.sync(&["latest".into()]);
    assert_eq!(state.active[0].id(), "latest");
    assert!(
        notices
            .join("\n")
            .contains("late plugin worker wake failure")
    );
    assert!(state.discovery_error().is_none());
}

#[test]
fn current_domain_and_late_errors_retain_the_catalog_until_an_explicit_successful_retry() {
    let fixture = Fixture::new();
    fixture.plugin("retained");
    let invalid = fixture.0.join("not-a-folder");
    std::fs::write(&invalid, b"owned sentinel").unwrap();
    let mut state = PluginState::default();
    state.accept_scan(mp::scan(&fixture.0));
    state.sync(&["retained".into()]);
    let (wake, ready, release) = held_wake(true);
    state.scan(Some(invalid.clone()), true, &wake).unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(!state.poll_discovery().changed);
    release.send(()).unwrap();
    finish_discovery(&mut state);
    let error = state.discovery_error().unwrap();
    assert!(error.contains("plugins folder") && error.contains("previous plugin catalog"));
    assert!(error.contains("late plugin worker wake failure"));
    assert_eq!(state.active[0].id(), "retained");
    assert!(!state.poll_discovery().changed && !state.discovery_running());
    assert_eq!(std::fs::read(invalid).unwrap(), b"owned sentinel");

    state
        .scan(Some(fixture.0.clone()), true, &Wake::new(|_| {}))
        .unwrap();
    finish_discovery(&mut state);
    assert!(state.discovery_error().is_none());
    state.sync(&["retained".into()]);
    assert_eq!(state.active[0].id(), "retained");
}

#[test]
fn close_and_keep_running_resume_the_latest_input_without_overlapping_or_admitting_late_work() {
    let fixture = Fixture::new();
    fixture.plugin("resumed");
    let root = fixture.0.clone();
    let mut state = PluginState::default();
    let (wake, ready, release) = held_wake(false);
    let (cancel_tx, cancel_rx) = mpsc::channel();
    state
        .scan_using(
            Request {
                root: root.clone(),
                notify: true,
            },
            &wake,
            move |cancel| {
                cancel_tx.send(cancel.clone()).unwrap();
                mp::scan(&root)
            },
        )
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    let cancel = cancel_rx.recv_timeout(TIMEOUT).unwrap();
    for _ in 0..2 {
        state.block_actions();
        assert!(cancel.is_cancelled() && state.discovery_running());
        assert!(
            state
                .scan(None, false, &Wake::new(|_| {}))
                .unwrap_err()
                .contains("Keep running")
        );
        state.resume_actions();
        state.resume_discovery(&Wake::new(|_| {})).unwrap();
        assert!(!state.poll_discovery().changed && state.all.is_empty());
    }
    release.send(()).unwrap();
    assert!(
        finish_discovery(&mut state)
            .iter()
            .any(|message| message.contains("Found 1 plugins"))
    );
    assert_eq!(state.all[0].id(), "resumed");
    state.sync(&["resumed".into()]);
    let error = state.scan(None, false, &Wake::new(|_| {})).unwrap_err();
    assert!(error.contains("settings/plugins folder"));
    assert!(!state.discovery_running());
    assert_eq!(state.active[0].id(), "resumed");
}
