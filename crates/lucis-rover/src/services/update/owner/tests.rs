use super::*;
use std::{
    fs,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
    },
    thread,
    time::Instant,
};

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn request() -> Request {
    Request {
        source: Err("owned source unavailable".into()),
        install: true,
        background: true,
    }
}

#[test]
fn failed_work_retains_a_fresh_inventory_and_original_diagnostics() {
    let (sender, events) = mpsc::sync_channel(8);
    let rows = vec![Installed {
        version: "2.0.0".into(),
        running: false,
        selected: false,
        started_ok: false,
        failed: false,
        has_backup: false,
    }];
    assert_eq!(
        complete_with_inventory(
            Err("owned selection failure after publication".into()),
            Ok(rows.clone()),
            &sender,
            &wake()
        )
        .unwrap_err(),
        "owned selection failure after publication"
    );
    let Event::Installed(actual) = events.try_recv().unwrap() else {
        panic!("fresh installed snapshot was lost")
    };
    assert_eq!(actual, rows);
    let error = complete_with_inventory(
        Err("owned publication receipt failure".into()),
        Err("owned inventory failure".into()),
        &sender,
        &wake(),
    )
    .unwrap_err();
    assert!(
        error.contains("owned publication receipt failure")
            && error.contains("owned inventory failure")
    );
}

#[test]
fn cleanup_diagnostics_remain_visible_after_later_checks() {
    let mut updater = Updater::new(&wake());
    updater
        .start_using(Work::Housekeeping(3), |_, sender, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), move || {
                sender
                    .send(Event::Cleanup(vec!["owned legacy version was kept".into()]))
                    .unwrap();
                Ok(Done::Housekept)
            })
        })
        .unwrap();
    let update = finish(&mut updater);
    assert_eq!(update.notices, ["owned legacy version was kept"]);
    assert_eq!(
        updater.state.cleanup_notes,
        ["owned legacy version was kept"]
    );
    updater
        .check(Err("owned later check failed".into()), false, false)
        .unwrap();
    assert!(finish(&mut updater).failed);
    assert_eq!(
        updater.state.cleanup_notes,
        ["owned legacy version was kept"]
    );
}

#[test]
fn startup_health_diagnostics_survive_later_checks_and_keep_running() {
    let mut updater = Updater::new(&wake());
    updater.startup_notice = Some("owned restore warning".into());
    updater.report_health_issue("owned startup acknowledgment failure".into());
    let update = updater.poll();
    assert!(update.failed);
    assert_eq!(
        update.notices,
        ["owned restore warning\nowned startup acknowledgment failure"]
    );
    updater
        .check(Err("owned later update failure".into()), false, false)
        .unwrap();
    assert!(finish(&mut updater).failed);
    updater.begin_shutdown();
    updater.keep_running();
    assert_eq!(
        updater.state.health_issue.as_deref(),
        Some("owned startup acknowledgment failure")
    );
    assert!(updater.poll().notices.is_empty());
}

fn finish(updater: &mut Updater) -> Update {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut all = Update::default();
    while updater.is_busy() {
        let update = updater.poll();
        all.notices.extend(update.notices);
        all.failed |= update.failed;
        all.switched |= update.switched;
        assert!(Instant::now() < deadline, "Owned update task did not exit");
        thread::sleep(Duration::from_millis(1));
    }
    all
}

struct Release(Arc<Barrier>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.wait();
    }
}

#[test]
fn accepted_ready_receipt_survives_shutdown_until_actual_task_exit() {
    let release = Arc::new(Barrier::new(2));
    let worker_release = release.clone();
    let (ready, wait) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-app-update-"))
        {
            ready.send(()).unwrap();
            worker_release.wait();
        }
    });
    let mut updater = Updater::new(&wake);
    updater
        .start_using(Work::Check(request()), |_, sender, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), move || {
                sender.send(Event::Ready("9.0.0".into())).unwrap();
                Ok(Done::Checked("owned installation completed".into()))
            })
        })
        .unwrap();
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    let release = Release(release);
    assert!(!updater.poll().failed);
    assert_eq!(updater.state.ready.as_deref(), Some("9.0.0"));
    assert!(updater.is_busy());
    updater.begin_shutdown();
    assert!(
        updater
            .check(Err("must not start".into()), true, false)
            .is_err()
    );
    updater.keep_running();
    assert!(
        updater
            .check(Err("must not overlap".into()), true, false)
            .is_err()
    );
    drop(release);
    assert!(!finish(&mut updater).failed);
    assert!(updater.state.message.as_ref().is_some_and(Result::is_ok));
}

#[test]
fn late_failure_preserves_confirmed_installation_without_replaying_work() {
    let wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-app-update-"))
        {
            panic!("owned late update wake failed");
        }
    });
    let mut updater = Updater::new(&wake);
    let calls = Arc::new(AtomicUsize::new(0));
    let performed = calls.clone();
    updater
        .start_using(Work::Check(request()), |_, sender, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), move || {
                performed.fetch_add(1, AtomicOrdering::Relaxed);
                sender.send(Event::Ready("9.0.0".into())).unwrap();
                Ok(Done::Checked("owned installation completed".into()))
            })
        })
        .unwrap();
    let update = finish(&mut updater);
    assert!(update.failed);
    assert_eq!(updater.state.ready.as_deref(), Some("9.0.0"));
    assert!(
        update
            .notices
            .iter()
            .any(|notice| notice.contains("owned late update wake failed"))
    );
    assert_eq!(calls.load(AtomicOrdering::Relaxed), 1);
    assert!(updater.poll().notices.is_empty());
}

#[test]
fn failed_background_check_stays_visible_and_does_not_restart_per_frame() {
    let mut updater = Updater::new(&wake());
    updater
        .check(Err("owned source unavailable".into()), false, true)
        .unwrap();
    let update = finish(&mut updater);
    assert!(update.failed);
    assert!(
        update
            .notices
            .iter()
            .any(|notice| notice.contains("owned source unavailable"))
    );
    assert!(updater.state.checked);
    assert_eq!(
        updater.state.message,
        Some(Err("owned source unavailable".into()))
    );
    assert!(updater.poll().notices.is_empty());
}

#[test]
fn spawn_failure_settles_an_unstarted_request_and_allows_explicit_retry() {
    let mut updater = Updater::new(&wake());
    let error = updater
        .start_using(Work::Check(request()), |_, _, _| {
            Err(TaskError::Spawn {
                name: "owned-update".into(),
                error: std::io::Error::other("owned spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("owned spawn failure"));
    assert!(!updater.is_busy());
    assert!(updater.state.busy.is_none());
    assert!(updater.state.message.as_ref().is_some_and(Result::is_err));
    updater
        .check(Err("owned explicit retry".into()), false, false)
        .unwrap();
    assert!(finish(&mut updater).failed);
    assert_eq!(
        updater.state.message,
        Some(Err("owned explicit retry".into()))
    );
}

#[test]
fn startup_check_waits_for_housekeeping_exit_and_uses_its_captured_request() {
    let mut updater = Updater::new(&wake());
    updater
        .start_using(Work::Housekeeping(3), |_, _, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), || {
                Ok(Done::Housekept)
            })
        })
        .unwrap();
    updater.startup = Some(request());
    let checks = Arc::new(AtomicUsize::new(0));
    let deadline = Instant::now() + Duration::from_secs(10);
    while updater.is_busy() {
        let checks = checks.clone();
        let update = updater.poll_using(move |work, _, wake| {
            let Work::Check(request) = work else {
                panic!("Unexpected owned follow-up")
            };
            assert_eq!(request.source, Err("owned source unavailable".into()));
            assert!(request.install && request.background);
            checks.fetch_add(1, AtomicOrdering::Relaxed);
            tasks::spawn("app-update", wake, CancelToken::default(), || {
                Ok(Done::Checked("owned follow-up completed".into()))
            })
        });
        assert!(!update.failed);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(checks.load(AtomicOrdering::Relaxed), 1);
}

#[test]
fn owned_folder_manifest_produces_a_real_snapshot_without_installing_or_networking() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "lucis-owned-update-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, AtomicOrdering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let manifest = root.join("update.json");
    fs::write(
        &manifest,
        br#"{"version":"9.0.0","notes":"owned fixture","url":"owned.zip"}"#,
    )
    .unwrap();
    let mut updater = Updater::new(&wake());
    updater
        .check(Ok(Source::Folder(root.clone())), false, false)
        .unwrap();
    updater.begin_shutdown();
    assert!(!finish(&mut updater).failed);
    assert_eq!(updater.state.available.as_ref().unwrap().version, "9.0.0");
    assert!(updater.state.ready.is_none());
    assert!(!root.join("owned.zip").exists());
    assert_eq!(
        fs::read(&manifest).unwrap(),
        br#"{"version":"9.0.0","notes":"owned fixture","url":"owned.zip"}"#
    );
    fs::remove_file(manifest).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn paused_restore_blocks_startup_and_retains_an_accepted_retry_until_actual_exit() {
    let release = Arc::new(Barrier::new(2));
    let worker_release = release.clone();
    let (ready, wait) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-app-update-"))
        {
            ready.send(()).unwrap();
            worker_release.wait();
        }
    });
    let mut updater = Updater::new(&wake);
    updater.state.restore_issue = Some("owned interrupted restore".into());
    updater.startup_notice = updater.state.restore_issue.clone();
    assert!(updater.startup(3, Some(request())).is_err());
    assert!(!updater.is_busy());
    assert!(
        updater
            .poll()
            .notices
            .iter()
            .any(|notice| notice.contains("owned interrupted"))
    );
    assert!(
        updater
            .check(Err("must not start".into()), true, true)
            .is_err()
    );
    updater
        .start_using(Work::Restore(true), |_, sender, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), move || {
                sender.send(Event::RestoreResolved(true)).unwrap();
                Ok(Done::RestoreRearmed)
            })
        })
        .unwrap();
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    let release = Release(release);
    assert!(!updater.poll().switched);
    assert!(updater.state.restore_issue.is_none());
    assert_eq!(updater.state.ready.as_deref(), Some(VERSION));
    assert!(updater.is_busy());
    updater.begin_shutdown();
    assert!(updater.resolve_restore(false).is_err());
    updater.keep_running();
    assert!(updater.resolve_restore(false).is_err());
    drop(release);
    let update = finish(&mut updater);
    assert!(!update.failed);
    assert!(update.switched);
}

#[test]
fn confirmed_restore_cancellation_survives_a_later_inventory_failure() {
    let mut updater = Updater::new(&wake());
    updater.state.restore_issue = Some("owned interrupted restore".into());
    updater
        .start_using(Work::Restore(false), |_, sender, wake| {
            tasks::spawn("app-update", wake, CancelToken::default(), move || {
                sender.send(Event::RestoreResolved(false)).unwrap();
                Err("owned installed-version inventory failed".into())
            })
        })
        .unwrap();
    let update = finish(&mut updater);
    assert!(update.failed);
    assert!(!update.switched);
    assert!(updater.state.restore_issue.is_none());
    assert!(updater.state.ready.is_none());
    assert!(
        update
            .notices
            .iter()
            .any(|notice| notice.contains("owned installed-version"))
    );
    assert!(updater.poll().notices.is_empty());
}
