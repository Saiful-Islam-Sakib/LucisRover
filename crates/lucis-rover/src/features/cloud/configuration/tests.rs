use super::*;
use crate::cloud::{Conn, Kind, Metadata};
use std::{
    fs, io,
    path::PathBuf,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

mod snapshot_recovery;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-cloud-config-owner-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> PathBuf {
        self.0.join(crate::cloud::FILE)
    }

    fn state(&self, conns: &[Conn]) -> CloudState {
        let mut metadata = Metadata::open(&self.path()).unwrap();
        metadata.save(conns).unwrap();
        CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn connection() -> Conn {
    Conn {
        id: "mp010203".into(),
        name: "Owned request fixture".into(),
        kind: Kind::Sftp,
        values: [("host".into(), "fixture.invalid".into())].into(),
        root: String::new(),
        letter: None,
        folder: None,
        automount: true,
        read_only: false,
    }
}

fn change() -> Change {
    Change::Save {
        previous: None,
        connection: connection(),
    }
}

fn start(
    state: &mut CloudState,
    change: Change,
    wake: Wake,
    work: impl FnOnce(SyncSender<Event>, CancelToken) -> Result<(), String> + Send + 'static,
) {
    state
        .start_configuration_using(change, move |events, cancel| {
            let worker_cancel = cancel.clone();
            tasks::spawn("cloud-configuration", &wake, cancel, move || {
                work(events, worker_cancel)
            })
        })
        .unwrap();
}

fn finish(state: &mut CloudState) -> Update {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(update) = state.poll_configuration() {
            return update;
        }
        assert!(
            Instant::now() < deadline,
            "Owned cloud request did not exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

struct Release(Arc<Barrier>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.wait();
    }
}

#[test]
fn intent_precedes_work_and_receipts_wait_for_actual_exit_without_close_or_overlap_abandonment() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    let path = fixture.path();
    let barrier = Arc::new(Barrier::new(2));
    let worker_barrier = barrier.clone();
    let (entered, receiver) = mpsc::channel();
    let held = Arc::new(AtomicBool::new(false));
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-configuration"))
            && !held.swap(true, Ordering::AcqRel)
        {
            entered.send(()).unwrap();
            worker_barrier.wait();
        }
    });
    start(&mut state, change(), wake, move |events, _| {
        assert!(Metadata::open(&path).unwrap().pending_change().is_some());
        events.send(Event::Receipt(Receipt::Saved)).unwrap();
        Ok(())
    });
    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    state.block_configuration();
    assert!(state.configuration_running());
    assert!(state.poll_configuration().is_none());
    assert!(state.conns.is_empty());
    assert_eq!(
        Metadata::open(&fixture.path())
            .unwrap()
            .pending_change()
            .unwrap()
            .receipt,
        Some(Receipt::Saved)
    );
    assert!(
        state
            .start_configuration_using(change(), |_, _| panic!("overlap must not spawn"))
            .is_err()
    );
    state.resume_configuration();
    assert!(state.configuration_running());
    drop(release);
    let update = finish(&mut state);
    assert!(update.error.is_none());
    assert!(update.completed.is_some());
    assert_eq!(state.conns, [connection()]);
    assert!(state.startup_connections().is_ok());
}

#[test]
fn domain_and_late_wake_failures_preserve_saved_receipts_and_pause_restart_without_replay() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    let wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-configuration"))
        {
            panic!("injected late cloud wake failure");
        }
    });
    start(&mut state, change(), wake, |events, _| {
        events.send(Event::Receipt(Receipt::Saved)).unwrap();
        Err("injected post-save connection failure".into())
    });
    let update = finish(&mut state);
    let error = update.error.unwrap();
    assert!(
        error.contains("post-save connection") && error.contains("late cloud wake"),
        "{error}"
    );
    assert!(update.completed.is_none());
    assert_eq!(
        state.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    assert!(state.conns.is_empty());
    assert!(!state.configuration_running());
    let restarted = CloudState::from_loaded(&Wake::new(|_| {}), Metadata::open(&fixture.path()));
    assert!(restarted.startup_connections().is_err());
    assert_eq!(
        restarted.pending_change().unwrap().change.connection(),
        &connection()
    );
}

#[test]
fn missing_or_panicked_outcomes_are_explicit_unconfirmed_intents_and_never_automatic_retries() {
    for panic_worker in [false, true] {
        let fixture = Fixture::new();
        let mut state = fixture.state(&[]);
        let count = Arc::new(AtomicUsize::new(0));
        let worker_count = count.clone();
        start(&mut state, change(), Wake::new(|_| {}), move |_, _| {
            worker_count.fetch_add(1, Ordering::Relaxed);
            assert!(!panic_worker, "injected unknown cloud effects");
            Ok(())
        });
        let update = finish(&mut state);
        assert!(update.error.is_some());
        assert!(update.completed.is_none());
        assert_eq!(
            state.pending_change().unwrap().receipt,
            Some(Receipt::Unconfirmed)
        );
        assert!(state.startup_connections().is_err());
        state.retry_persistence().unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(state.pending_change().is_some());
    }
}

#[test]
fn failed_intent_publication_does_not_spawn_and_spawn_failure_settles_only_an_unstarted_record() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    {
        let _reader = lucis_rover_ops::osfs::open_snapshot(&fixture.path()).unwrap();
        let error = state
            .start_configuration_using(change(), |_, _| panic!("Unpublished intent must not spawn"))
            .unwrap_err();
        assert!(error.contains("no backend command was started"), "{error}");
        assert!(state.persistence_pending());
        assert!(!state.configuration_running());
        assert_eq!(
            state.pending_change().unwrap().receipt,
            Some(Receipt::Unchanged)
        );
    }
    state.retry_persistence().unwrap();
    state
        .metadata
        .as_mut()
        .unwrap()
        .finish_change(false)
        .unwrap();
    let error = state
        .start_configuration_using(change(), |_, _| {
            Err(TaskError::Spawn {
                name: "cloud-configuration".into(),
                error: io::Error::other("injected spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("spawn failure"));
    assert!(!state.configuration_running());
    assert!(
        !state.persistence_pending(),
        "{:?}",
        state.persistence_error
    );
    assert!(state.pending_change().is_none());
    assert!(
        Metadata::open(&fixture.path())
            .unwrap()
            .connections()
            .is_empty()
    );
}

#[test]
fn receipt_publication_failure_retains_the_result_and_metadata_retry_does_not_repeat_backend_work()
{
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    let barrier = Arc::new(Barrier::new(2));
    let worker_barrier = barrier.clone();
    let (entered, receiver) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let worker_count = count.clone();
    start(&mut state, change(), Wake::new(|_| {}), move |events, _| {
        worker_count.fetch_add(1, Ordering::Relaxed);
        entered.send(()).unwrap();
        worker_barrier.wait();
        events.send(Event::Receipt(Receipt::Saved)).unwrap();
        Ok(())
    });
    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    let reader = lucis_rover_ops::osfs::open_snapshot(&fixture.path()).unwrap();
    drop(release);
    let update = finish(&mut state);
    assert!(update.error.is_some());
    assert!(state.persistence_pending());
    assert_eq!(
        state.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    assert!(state.conns.is_empty());
    assert!(state.retry_persistence().is_err());
    drop(reader);
    state.retry_persistence().unwrap();
    assert!(!state.persistence_pending());
    assert_eq!(
        Metadata::open(&fixture.path())
            .unwrap()
            .pending_change()
            .unwrap()
            .receipt,
        Some(Receipt::Saved)
    );
    assert!(state.startup_connections().is_err());
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn normal_close_does_not_cancel_accepted_work_but_explicit_read_cancellation_remains_owned() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    let (accepted, receiver) = mpsc::channel();
    let (proceed, worker_proceed) = mpsc::channel();
    start(
        &mut state,
        change(),
        Wake::new(|_| {}),
        move |events, cancel| {
            accepted.send(cancel.clone()).unwrap();
            worker_proceed.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(cancel.is_cancelled());
            events.send(Event::Receipt(Receipt::Unchanged)).unwrap();
            Err("explicitly cancelled before remote mutation".into())
        },
    );
    let token = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    state.block_configuration();
    assert!(!token.is_cancelled());
    state.cancel_configuration();
    assert!(token.is_cancelled());
    assert!(state.configuration_running());
    proceed.send(()).unwrap();
    let update = finish(&mut state);
    assert!(update.error.unwrap().contains("explicitly cancelled"));
    assert!(state.conns.is_empty());
    assert!(state.pending_change().is_none());
    assert!(!state.configuration_running());
}

#[test]
fn advice_to_try_again_is_added_only_when_the_change_left_nothing_behind() {
    for (receipt, advised) in [(Receipt::Unchanged, true), (Receipt::Saved, false)] {
        let fixture = Fixture::new();
        let mut state = fixture.state(&[]);
        start(&mut state, change(), Wake::new(|_| {}), move |events, _| {
            events.send(Event::Receipt(receipt)).unwrap();
            Err("Connection verification failed: dial tcp: i/o timeout".into())
        });
        let error = finish(&mut state).error.unwrap();
        assert_eq!(
            error.starts_with("Couldn't reach the service."),
            advised,
            "{error}"
        );
    }
}

fn pending_receipt(state: &mut CloudState, receipt: Receipt) {
    let metadata = state.metadata.as_mut().unwrap();
    metadata.begin_change(change(), &state.conns).unwrap();
    metadata.record_receipt(receipt).unwrap();
}

#[test]
fn known_reconciliation_waits_for_exit_then_persists_offline_without_backend_replay() {
    let fixture = Fixture::new();
    let mut other = connection();
    other.id = "owned-other".into();
    let mut state = fixture.state(&[other]);
    pending_receipt(&mut state, Receipt::Saved);
    let barrier = Arc::new(Barrier::new(2));
    let worker_barrier = barrier.clone();
    let (entered, receiver) = mpsc::channel();
    let held = AtomicBool::new(false);
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-configuration-check"))
            && !held.swap(true, Ordering::AcqRel)
        {
            entered.send(()).unwrap();
            worker_barrier.wait();
        }
    });
    state
        .start_reconciliation_using(true, &wake, |_| {
            Ok(Some(crate::cloud::Inspection {
                saved_fields_match: true,
                ..Default::default()
            }))
        })
        .unwrap();
    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    state.block_configuration();
    assert!(state.poll_configuration().is_none());
    assert_eq!(state.conns.len(), 1);
    assert!(state.pending_change().is_some());
    state.resume_configuration();
    drop(release);
    let update = finish(&mut state);
    assert!(update.error.is_none());
    assert!(update.notice.unwrap().contains("was recorded"));
    assert!(update.completed.is_none());
    assert_eq!(state.conns.len(), 2);
    assert!(state.conns.iter().all(|conn| !conn.automount));
    let restarted = Metadata::open(&fixture.path()).unwrap();
    assert!(restarted.ready().is_ok());
    assert!(restarted.connections().iter().all(|conn| !conn.automount));
}

#[test]
fn a_recheck_clears_an_unfinished_new_connection_only_when_rclone_has_no_trace_of_it() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    pending_receipt(&mut state, Receipt::Unconfirmed);
    let wake = Wake::new(|_| {});
    state
        .start_reconciliation_using(false, &wake, |_| {
            Ok(Some(crate::cloud::Inspection {
                saved_fields_match: true,
                ..Default::default()
            }))
        })
        .unwrap();
    assert!(
        finish(&mut state)
            .notice
            .unwrap()
            .contains("Nothing was changed")
    );
    assert!(state.pending_change().is_some());
    state
        .start_reconciliation_using(false, &wake, |_| {
            Ok(Some(crate::cloud::Inspection {
                previous_fields_match: true,
                remote_absent: true,
                ..Default::default()
            }))
        })
        .unwrap();
    let update = finish(&mut state);
    assert!(update.error.is_none());
    assert!(update.notice.unwrap().contains("cleared"));
    assert!(state.pending_change().is_none());
    assert!(state.conns.is_empty());
    let restarted = Metadata::open(&fixture.path()).unwrap();
    assert!(restarted.ready().is_ok());
    assert!(restarted.connections().is_empty());
}

#[test]
fn an_unconfirmed_edit_or_removal_is_never_cleared_by_a_recheck() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[connection()]);
    let metadata = state.metadata.as_mut().unwrap();
    metadata
        .begin_change(
            Change::Remove {
                connection: connection(),
            },
            &state.conns,
        )
        .unwrap();
    metadata.record_receipt(Receipt::Unconfirmed).unwrap();
    state
        .start_reconciliation_using(false, &Wake::new(|_| {}), |_| {
            Ok(Some(crate::cloud::Inspection {
                remote_absent: true,
                ..Default::default()
            }))
        })
        .unwrap();
    assert!(
        finish(&mut state)
            .notice
            .unwrap()
            .contains("Nothing was changed")
    );
    assert_eq!(
        state.pending_change().unwrap().receipt,
        Some(Receipt::Unconfirmed)
    );
    assert_eq!(state.conns.len(), 1);
}

#[test]
fn public_rechecks_cannot_upgrade_unknown_receipts_or_apply_mismatched_known_outcomes() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    pending_receipt(&mut state, Receipt::Unconfirmed);
    let wake = Wake::new(|_| {});
    assert!(
        state
            .start_reconciliation_using(true, &wake, |_| panic!(
                "Unknown effects must not be applied"
            ))
            .is_err()
    );
    state
        .start_reconciliation_using(false, &wake, |_| {
            Ok(Some(crate::cloud::Inspection {
                saved_fields_match: true,
                ..Default::default()
            }))
        })
        .unwrap();
    let update = finish(&mut state);
    assert!(update.notice.unwrap().contains("Nothing was changed"));
    assert_eq!(
        state.pending_change().unwrap().receipt,
        Some(Receipt::Unconfirmed)
    );
    assert!(state.conns.is_empty());
    state
        .metadata
        .as_mut()
        .unwrap()
        .record_receipt(Receipt::Saved)
        .unwrap();
    state
        .start_reconciliation_using(true, &wake, |_| Ok(Some(Default::default())))
        .unwrap();
    assert!(finish(&mut state).error.unwrap().contains("don't match"));
    assert_eq!(
        state.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    assert!(state.conns.is_empty());
}

#[test]
fn reconciliation_retains_read_and_late_errors_and_does_not_block_safe_close_for_read_only_failure()
{
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    pending_receipt(&mut state, Receipt::Saved);
    let wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-configuration-check"))
        {
            panic!("injected recheck wake failure");
        }
    });
    let (entered, receiver) = mpsc::channel();
    state
        .start_reconciliation_using(false, &wake, move |_| {
            entered.send(()).unwrap();
            Err("injected read-only check failure".into())
        })
        .unwrap();
    receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    state.block_configuration();
    let update = finish(&mut state);
    let error = update.error.unwrap();
    assert!(
        error.contains("check failure") && error.contains("wake failure"),
        "{error}"
    );
    assert!(!update.pause_close);
    assert!(state.conns.is_empty());
    assert!(state.pending_change().is_some());
    state.resume_configuration();
    assert!(state.startup_connections().is_err());
}

#[test]
fn failed_offline_reconciliation_save_is_retained_and_retry_never_runs_the_check_again() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    pending_receipt(&mut state, Receipt::Saved);
    let count = Arc::new(AtomicUsize::new(0));
    let worker_count = count.clone();
    state
        .start_reconciliation_using(true, &Wake::new(|_| {}), move |_| {
            worker_count.fetch_add(1, Ordering::Relaxed);
            Ok(Some(crate::cloud::Inspection {
                saved_fields_match: true,
                ..Default::default()
            }))
        })
        .unwrap();
    let reader = lucis_rover_ops::osfs::open_snapshot(&fixture.path()).unwrap();
    let update = finish(&mut state);
    assert!(update.error.unwrap().contains("could not be saved"));
    assert!(state.persistence_pending());
    assert_eq!(state.conns.len(), 1);
    assert!(!state.conns[0].automount);
    drop(reader);
    state.retry_persistence().unwrap();
    assert!(!state.persistence_pending());
    assert!(state.pending_change().is_none());
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert!(Metadata::open(&fixture.path()).unwrap().ready().is_ok());
}

#[test]
fn known_deletion_reconciliation_requires_fresh_absence_and_preserves_other_shortcuts_offline() {
    let fixture = Fixture::new();
    let connection = connection();
    let mut other = connection.clone();
    other.id = "owned-other".into();
    let mut state = fixture.state(&[connection.clone(), other.clone()]);
    let metadata = state.metadata.as_mut().unwrap();
    metadata
        .begin_change(Change::Remove { connection }, &state.conns)
        .unwrap();
    metadata.record_receipt(Receipt::Deleted).unwrap();
    state
        .start_reconciliation_using(true, &Wake::new(|_| {}), |_| {
            Ok(Some(crate::cloud::Inspection {
                saved_fields_match: true,
                ..Default::default()
            }))
        })
        .unwrap();
    assert!(finish(&mut state).error.is_some());
    assert_eq!(state.conns.len(), 2);
    state
        .start_reconciliation_using(true, &Wake::new(|_| {}), |_| {
            Ok(Some(crate::cloud::Inspection {
                remote_absent: true,
                ..Default::default()
            }))
        })
        .unwrap();
    assert!(finish(&mut state).error.is_none());
    other.automount = false;
    assert_eq!(state.conns, [other.clone()]);
    assert_eq!(
        Metadata::open(&fixture.path()).unwrap().connections(),
        &[other]
    );
}
