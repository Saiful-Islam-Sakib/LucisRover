use super::*;
use crate::cloud::SnapshotChoice;
use crate::features::cloud::configuration::recovery::Outcome;

fn resolved(work: crate::cloud::ResolutionWork) -> Result<Option<Outcome>, String> {
    work.execute()
        .map(|result| Some(Outcome::Resolved(Box::new(result))))
}

fn held_wake() -> (Wake, mpsc::Receiver<()>, Arc<Barrier>) {
    let barrier = Arc::new(Barrier::new(2));
    let worker_barrier = barrier.clone();
    let (entered, receiver) = mpsc::channel();
    let held = AtomicBool::new(false);
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-snapshot-recovery"))
            && !held.swap(true, Ordering::AcqRel)
        {
            entered.send(()).unwrap();
            worker_barrier.wait();
        }
    });
    (wake, receiver, barrier)
}

#[test]
fn read_review_waits_for_exit_and_close_cancellation_does_not_reopen_or_modify_files() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[connection()]);
    let original = fs::read(fixture.path()).unwrap();
    let metadata = state.metadata.as_ref().unwrap().clone();
    let (wake, entered, barrier) = held_wake();
    state
        .start_recovery_using(false, &wake, move |_| {
            metadata
                .recovery_review()
                .map(|review| Some(Outcome::Review(Box::new(review))))
                .map_err(|error| error.to_string())
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    assert!(state.poll_configuration().is_none());
    assert!(state.recovery_dialog.is_none());
    assert!(state.configuration_running());
    state.block_configuration();
    state.resume_configuration();
    drop(release);
    let update = finish(&mut state);
    assert!(update.error.is_none());
    assert!(update.notice.unwrap().contains("cancelled"));
    assert!(state.recovery_dialog.is_none());
    assert!(!state.configuration_running());
    assert!(!state.persistence_pending());
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}

#[test]
fn accepted_resolution_keeps_ui_ownership_through_close_and_actual_exit_without_ordinary_retry() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[connection()]);
    let metadata = state.metadata.as_ref().unwrap();
    let work = metadata.prepare_resolution(
        metadata.recovery_review().unwrap(),
        SnapshotChoice::Current,
        false,
    );
    let (token, receiver) = mpsc::channel();
    let (wake, entered, barrier) = held_wake();
    state
        .start_recovery_using(true, &wake, move |cancel| {
            token.send(cancel.clone()).unwrap();
            resolved(work)
        })
        .unwrap();
    let token = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    assert!(state.conns[0].automount);
    assert!(!Metadata::open(&fixture.path()).unwrap().connections()[0].automount);
    assert!(state.snapshot_recovery_applying());
    assert!(state.retry_persistence().is_err());
    state.block_configuration();
    assert!(!token.is_cancelled());
    assert!(state.poll_configuration().is_none());
    state.resume_configuration();
    assert!(state.configuration_running());
    drop(release);
    let update = finish(&mut state);
    assert!(update.error.is_none());
    assert!(
        update
            .notice
            .unwrap()
            .contains("without changing the backend")
    );
    assert!(!state.conns[0].automount);
    assert!(!state.persistence_pending());
    assert!(state.startup_connections().is_ok());
    let archives = state.snapshot_archives().unwrap();
    assert!(archives.primary.as_ref().unwrap().is_file());
    assert!(archives.recovery.is_file());
    assert!(archives.live.is_file());
}

#[test]
fn missing_outcome_keeps_unsaved_live_data_and_requires_review_instead_of_save_acknowledgment() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    pending_receipt(&mut state, Receipt::Saved);
    {
        let _reader = lucis_rover_ops::osfs::open_snapshot(&fixture.path()).unwrap();
        assert!(
            state
                .metadata
                .as_mut()
                .unwrap()
                .finish_change(true)
                .is_err()
        );
    }
    state.conns = state.metadata.as_ref().unwrap().connections().to_vec();
    let original = fs::read(fixture.path()).unwrap();
    state
        .start_recovery_using(true, &Wake::new(|_| {}), |_| {
            panic!("injected snapshot worker failure before returning an outcome")
        })
        .unwrap();
    let update = finish(&mut state);
    assert!(update.pause_close);
    assert!(update.error.unwrap().contains("unconfirmed"));
    assert_eq!(state.conns.len(), 1);
    assert!(!state.conns[0].automount);
    assert!(state.metadata.as_ref().unwrap().is_dirty());
    assert!(
        state
            .retry_persistence()
            .unwrap_err()
            .contains("fresh review")
    );
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
    state.recover_persistence().unwrap();
    assert!(state.persistence_pending());
    assert!(state.retry_persistence().is_err());
    let metadata = state.metadata.as_ref().unwrap();
    let work = metadata.prepare_resolution(
        metadata.recovery_review().unwrap(),
        SnapshotChoice::Current,
        false,
    );
    state
        .start_recovery_using(true, &Wake::new(|_| {}), move |_| resolved(work))
        .unwrap();
    assert!(finish(&mut state).error.is_none());
    assert!(!state.snapshot_recovery_unresolved());
    assert!(!state.persistence_pending());
    assert!(state.startup_connections().is_ok());
}

#[test]
fn confirmed_resolution_survives_late_failure_but_domain_failure_stays_protected() {
    for domain_failure in [false, true] {
        let fixture = Fixture::new();
        let mut state = fixture.state(&[connection()]);
        let metadata = state.metadata.as_ref().unwrap();
        let work = metadata.prepare_resolution(
            metadata.recovery_review().unwrap(),
            SnapshotChoice::Current,
            false,
        );
        let wake = Wake::new(|_| {
            if thread::current()
                .name()
                .is_some_and(|name| name.starts_with("lucis-cloud-snapshot-recovery"))
            {
                panic!("injected late recovery wake failure");
            }
        });
        state
            .start_recovery_using(true, &wake, move |_| {
                if domain_failure {
                    Err("injected snapshot publication failure".into())
                } else {
                    resolved(work)
                }
            })
            .unwrap();
        let update = finish(&mut state);
        assert!(update.pause_close);
        let error = update.error.unwrap();
        assert!(error.contains("wake failure"));
        if domain_failure {
            assert!(error.contains("publication failure"));
            assert!(state.persistence_pending());
            assert!(state.conns[0].automount);
            assert!(state.retry_persistence().is_err());
            assert!(state.snapshot_archives().is_none());
        } else {
            assert!(update.notice.is_some());
            assert!(!state.persistence_pending());
            assert!(!state.snapshot_recovery_unresolved());
            assert!(!state.conns[0].automount);
            assert!(!Metadata::open(&fixture.path()).unwrap().connections()[0].automount);
            assert!(state.snapshot_archives().is_some());
        }
    }
}

#[test]
fn completed_resolution_cannot_replace_newer_unsaved_ui_metadata() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[connection()]);
    let metadata = state.metadata.as_ref().unwrap();
    let work = metadata.prepare_resolution(
        metadata.recovery_review().unwrap(),
        SnapshotChoice::Current,
        false,
    );
    let (wake, entered, barrier) = held_wake();
    state
        .start_recovery_using(true, &wake, move |_| resolved(work))
        .unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let release = Release(barrier);
    let mut newer = connection();
    newer.name = "Newer accepted in-memory metadata".into();
    assert!(
        state
            .metadata
            .as_mut()
            .unwrap()
            .save(std::slice::from_ref(&newer))
            .is_err()
    );
    state.conns = vec![newer.clone()];
    drop(release);
    let update = finish(&mut state);
    assert!(
        update
            .error
            .unwrap()
            .contains("No newer in-memory state was replaced")
    );
    assert_eq!(state.conns, [newer.clone()]);
    assert_eq!(state.metadata.as_ref().unwrap().connections(), [newer]);
    assert!(state.persistence_pending());
    assert!(state.retry_persistence().is_err());
}

#[test]
fn read_and_late_errors_are_retained_without_blocking_a_clean_close() {
    let fixture = Fixture::new();
    let mut state = fixture.state(&[]);
    let original = fs::read(fixture.path()).unwrap();
    let wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-snapshot-recovery"))
        {
            panic!("injected late review wake failure");
        }
    });
    state
        .start_recovery_using(false, &wake, |_| {
            Err("injected snapshot read failure".into())
        })
        .unwrap();
    let update = finish(&mut state);
    let error = update.error.unwrap();
    assert!(error.contains("snapshot read failure") && error.contains("wake failure"));
    assert!(!update.pause_close);
    assert!(!state.persistence_pending());
    assert_eq!(fs::read(fixture.path()).unwrap(), original);
}
