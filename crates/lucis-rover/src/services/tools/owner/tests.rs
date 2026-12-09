use super::*;
use crate::{
    services::tasks,
    tools::{
        Info,
        install::InstallOutcome,
        management::Receipt,
        tests::{TIMEOUT, held_wake},
        updates::UpdateCheck,
    },
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

fn info(version: &str) -> HashMap<Comp, Info> {
    HashMap::from([(
        Comp::Git,
        Info {
            path: Some("selected-git.exe".into()),
            version: Some(version.into()),
            ..Default::default()
        },
    )])
}

fn owner() -> Components {
    Components::new(&Wake::new(|_| {}))
}

fn poll_reads(owner: &mut Components) -> Update {
    owner.poll_using(|_, _, _| panic!("Unexpected component installation"))
}

fn finish_reads(owner: &mut Components) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(poll_reads(owner).notices);
        if !owner.reads_running() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Component read did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacements_coalesce_behind_actual_exit_and_never_accept_old_facts() {
    let mut owner = owner();
    owner.state.apply_detection(info("cached"));
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    owner
        .read_using(queries::Kind::Detect, true, move |cancel| {
            ready.send(()).unwrap();
            released.recv_timeout(TIMEOUT).unwrap();
            assert!(cancel.is_cancelled());
            let mut old = info("obsolete");
            old.get_mut(&Comp::Git).unwrap().error = Some("earlier read failure".into());
            queries::Report {
                info: Some(old),
                cancelled: true,
                ..Default::default()
            }
        })
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    let discarded = Arc::new(AtomicBool::new(false));
    let discard = discarded.clone();
    owner
        .read_using(queries::Kind::Updates, true, move |_| {
            discard.store(true, Ordering::Release);
            panic!("An obsolete pending read ran");
        })
        .unwrap();
    let latest = Arc::new(AtomicBool::new(false));
    let seen = latest.clone();
    owner
        .read_using(queries::Kind::Detect, true, move |_| {
            seen.store(true, Ordering::Release);
            queries::Report {
                info: Some(info("current")),
                ..Default::default()
            }
        })
        .unwrap();
    assert!(poll_reads(&mut owner).notices.is_empty());
    assert!(!discarded.load(Ordering::Acquire) && !latest.load(Ordering::Acquire));
    assert_eq!(
        owner.state.info[&Comp::Git].version.as_deref(),
        Some("cached")
    );
    release.send(()).unwrap();
    let notices = finish_reads(&mut owner);
    assert!(!discarded.load(Ordering::Acquire) && latest.load(Ordering::Acquire));
    assert_eq!(
        owner.state.info[&Comp::Git].version.as_deref(),
        Some("current")
    );
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("earlier read failure"))
    );
}

#[test]
fn current_partial_update_facts_and_source_errors_survive_a_late_exit_failure() {
    let (wake, ready, release) = held_wake(true);
    let mut owner = Components::new(&wake);
    owner
        .read_using(queries::Kind::Updates, true, |_| queries::Report {
            info: Some(info("1.0")),
            check: Some(UpdateCheck {
                available: [(Comp::Git, "2.0".into())].into(),
                checked: [Comp::Git].into(),
                errors: vec!["another source failed".into()],
                ..Default::default()
            }),
            long_paths: Some(Ok(false)),
            ..Default::default()
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(poll_reads(&mut owner).notices.is_empty());
    assert!(!owner.state.detected, "A result applied before actual exit");
    release.send(()).unwrap();
    let notices = finish_reads(&mut owner);
    assert!(owner.state.detected);
    assert_eq!(owner.state.available[&Comp::Git], "2.0");
    assert_eq!(owner.state.long_paths, Some(Ok(false)));
    let error = owner.state.message.as_ref().unwrap().as_ref().unwrap_err();
    assert!(error.contains("another source failed"));
    assert!(error.contains("late component worker wake failure"));
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("another source failed"))
    );
}

#[test]
fn shutdown_cancels_but_retains_reads_and_keep_running_preserves_the_latest_resume_intent() {
    let mut owner = owner();
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    owner
        .read_using(queries::Kind::Detect, true, move |cancel| {
            ready.send(()).unwrap();
            released.recv_timeout(TIMEOUT).unwrap();
            assert!(cancel.is_cancelled());
            queries::Report {
                cancelled: true,
                ..Default::default()
            }
        })
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    owner.begin_shutdown();
    assert!(owner.reads_running() && owner.state.requests_blocked);
    assert!(
        owner
            .action(Action::Install(Comp::Wsl))
            .unwrap_err()
            .contains("Keep running")
    );
    assert!(owner.action(Action::CheckUpdates).is_err());
    owner.keep_running();
    assert!(owner.reads_running() && !owner.state.requests_blocked);
    assert!(owner.resume == Some(queries::Kind::Detect));
    release.send(()).unwrap();
    finish_reads(&mut owner);
    assert!(!owner.state.detected);
    let resume = owner.resume.take().unwrap();
    owner
        .read_using(resume, false, |_| queries::Report {
            info: Some(info("resumed")),
            ..Default::default()
        })
        .unwrap();
    finish_reads(&mut owner);
    assert_eq!(
        owner.state.info[&Comp::Git].version.as_deref(),
        Some("resumed")
    );
}

#[test]
fn accepted_installer_waits_for_read_exit_and_survives_close_and_keep_running_without_replay() {
    let (wake, ready, release) = held_wake(false);
    let mut owner = Components::new(&wake);
    owner.state.apply_detection(info("selected"));
    owner
        .read_using(queries::Kind::Detect, true, |_| queries::Report {
            info: Some(info("obsolete")),
            ..Default::default()
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    owner.action(Action::Install(Comp::Git)).unwrap();
    owner.begin_shutdown();
    assert!(owner.installing() && owner.reads_running());
    poll_reads(&mut owner);
    assert!(owner.action(Action::UpdateAll).is_err());
    owner.keep_running();
    assert!(
        owner
            .action(Action::Install(Comp::Git))
            .unwrap_err()
            .contains("accepted")
    );
    owner.begin_shutdown();
    release.send(()).unwrap();
    let starts = AtomicUsize::new(0);
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    while owner.installing() || owner.reads_running() {
        let update = owner.poll_using(|_, receipts, wake| {
            starts.fetch_add(1, Ordering::AcqRel);
            tasks::spawn("component-test", wake, CancelToken::default(), move || {
                receipts.send(Receipt::Starting(Comp::Git, true)).unwrap();
                receipts
                    .send(Receipt::Installed(Comp::Git, Ok(InstallOutcome::default())))
                    .unwrap();
                Ok(vec![Comp::Git])
            })
        });
        assert!(!update.failed_installation);
        notices.extend(update.notices);
        assert!(Instant::now() < deadline, "Accepted installer did not exit");
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(starts.load(Ordering::Acquire), 1);
    assert_eq!(
        owner.state.info[&Comp::Git].version.as_deref(),
        Some("selected")
    );
    assert!(owner.closing && owner.resume == Some(queries::Kind::Detect));
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("Installers finished: Git"))
    );
    assert!(poll_reads(&mut owner).notices.is_empty());
}

#[test]
fn spawn_failure_is_known_unstarted_and_auto_refresh_does_not_erase_its_error_or_retry() {
    let mut owner = owner();
    owner.state.apply_detection(info("1.0"));
    owner.action(Action::Install(Comp::Git)).unwrap();
    owner.begin_shutdown();
    let update = owner.poll_using(|_, _, _| {
        Err(TaskError::Spawn {
            name: "component-test".into(),
            error: std::io::Error::other("injected spawn failure"),
        })
    });
    assert!(update.failed_installation && !owner.installing());
    assert!(update.notices[0].contains("No component installer task was started"));
    assert!(poll_reads(&mut owner).notices.is_empty());
    owner.keep_running();
    owner
        .read_using(queries::Kind::Detect, false, |_| queries::Report {
            info: Some(info("1.0")),
            ..Default::default()
        })
        .unwrap();
    finish_reads(&mut owner);
    assert!(
        owner
            .state
            .message
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .contains("injected spawn failure")
    );
    owner
        .read_using(queries::Kind::Detect, false, |_| {
            panic!("automatic rediscovery failure")
        })
        .unwrap();
    finish_reads(&mut owner);
    assert!(
        owner
            .state
            .installation_result
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .contains("injected spawn failure")
    );
    assert!(
        owner
            .state
            .message
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .contains("automatic rediscovery failure")
    );
}

#[test]
fn closing_and_installation_wait_for_hidden_status_exit_without_replaying_it() {
    let mut owner = owner();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = std::sync::Mutex::new(released);
    owner.everything_status = super::EverythingStatus::with_read(Arc::new(move |cancel| {
        seen.fetch_add(1, Ordering::AcqRel);
        ready.send(()).unwrap();
        released.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        assert!(cancel.is_cancelled());
        Ok(crate::everything::ReadStatus::Ready(Some(
            crate::everything::Info {
                version: "obsolete".into(),
                db_loaded: true,
            },
        )))
    }));
    owner.request_everything_status(true);
    poll_reads(&mut owner);
    waiting.recv_timeout(TIMEOUT).unwrap();
    owner.begin_shutdown();
    assert!(owner.reads_running());
    owner.keep_running();
    poll_reads(&mut owner);
    assert_eq!(calls.load(Ordering::Acquire), 1);
    owner.action(Action::Install(Comp::Everything)).unwrap();
    owner.begin_shutdown();
    assert!(owner.installing() && owner.reads_running());
    poll_reads(&mut owner);
    assert!(!owner.everything_status.checked);
    release.send(()).unwrap();
    let starts = AtomicUsize::new(0);
    let deadline = Instant::now() + TIMEOUT;
    while owner.installing() || owner.reads_running() {
        let update = owner.poll_using(|_, receipts, wake| {
            starts.fetch_add(1, Ordering::AcqRel);
            tasks::spawn("component-test", wake, CancelToken::default(), move || {
                receipts
                    .send(Receipt::Starting(Comp::Everything, false))
                    .unwrap();
                receipts
                    .send(Receipt::Installed(
                        Comp::Everything,
                        Ok(InstallOutcome::default()),
                    ))
                    .unwrap();
                Ok(vec![Comp::Everything])
            })
        });
        assert!(!update.failed_installation);
        assert!(
            Instant::now() < deadline,
            "Status/installation did not exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(starts.load(Ordering::Acquire), 1);
    assert_eq!(calls.load(Ordering::Acquire), 1);
    assert!(!owner.everything_status.checked && owner.everything_status.info.is_none());
    assert!(owner.closing);
}

#[test]
fn prerequisite_batch_uses_shared_close_ownership_and_reports_completion_only_after_actual_exit() {
    let (wake, ready, release) = held_wake(true);
    let mut owner = Components::new(&wake);
    owner.action(Action::InstallMissing(&Comp::CLOUD)).unwrap();
    assert!(owner.installing());
    assert!(owner.action(Action::Install(Comp::Git)).is_err());
    owner.poll_using(|request, receipts, wake| {
        assert!(
            matches!(request.kind, management::Kind::InstallMissing(comps) if comps == Comp::CLOUD)
        );
        tasks::spawn("component-test", wake, CancelToken::default(), move || {
            receipts
                .send(Receipt::Planned(Comp::CLOUD.to_vec()))
                .unwrap();
            for comp in Comp::CLOUD {
                receipts.send(Receipt::Starting(comp, false)).unwrap();
                receipts
                    .send(Receipt::Installed(comp, Ok(InstallOutcome::default())))
                    .unwrap();
            }
            Ok(Comp::CLOUD.to_vec())
        })
    });
    ready.recv_timeout(TIMEOUT).unwrap();
    owner.begin_shutdown();
    owner.keep_running();
    let pending = poll_reads(&mut owner);
    assert!(owner.installing());
    assert!(!pending.installation_completed);
    owner.begin_shutdown();
    release.send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    let completed = loop {
        let update = poll_reads(&mut owner);
        if update.installation_completed {
            break update;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    assert!(!owner.installing());
    assert!(completed.failed_installation);
    assert!(completed.notices[0].contains("Installers finished: rclone, WinFsp"));
    assert!(completed.notices[0].contains("late component worker wake failure"));
    assert!(!completed.notices[0].contains("unconfirmed"));
    assert!(owner.state.installation_result.as_ref().unwrap().is_err());
    assert!(!poll_reads(&mut owner).installation_completed);
}
