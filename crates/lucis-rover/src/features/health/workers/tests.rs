use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

fn report(temperature: i32) -> SmartReport {
    SmartReport {
        temperature_c: Some(temperature),
        ..SmartReport::default()
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "Health worker did not settle");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish(health: &mut Health) -> Update {
    let mut update = Update::default();
    until(|| {
        let next = health.poll();
        update.notices.extend(next.notices);
        update.administrator_failed |= next.administrator_failed;
        !health.native_running() && !health.administrator_running()
    });
    update
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn held_wake(fail: bool) -> (Wake, mpsc::Receiver<()>, Release) {
    let owner = thread::current().id();
    let released = Arc::new(AtomicBool::new(false));
    let release = Release(released.clone());
    let (tx, rx) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            tx.send(()).unwrap();
            until(|| released.load(Ordering::Acquire));
            assert!(!fail, "late health wake failed");
        }
    });
    (wake, rx, release)
}

#[test]
fn returned_native_facts_survive_a_late_wake_failure() {
    let mut health = Health::default();
    let (wake, returned, release) = held_wake(true);
    health
        .open_using(1, "current".into(), &wake, |_, _| Ok(report(35)))
        .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    drop(release);
    let update = finish(&mut health);
    let window = health.window.as_ref().unwrap();
    assert_eq!(window.report.temperature_c, Some(35));
    assert!(!window.loading);
    assert!(
        window
            .error
            .as_ref()
            .unwrap()
            .contains("late health wake failed")
    );
    assert!(
        update
            .notices
            .iter()
            .any(|message| message.contains("late health wake failed"))
    );
}

#[test]
fn native_source_diagnostics_survive_administrator_enrichment_and_reset_on_reopen() {
    use lucis_rover_storage::ReadIssue;
    for kind in [
        ReadIssueKind::Unsupported,
        ReadIssueKind::Unavailable,
        ReadIssueKind::InvalidData,
    ] {
        let mut health = Health::default();
        let issue = ReadIssue {
            source: "NVMe health log".into(),
            kind,
            detail: "supplied source outcome".into(),
        };
        let expected = issue.clone();
        let wake = Wake::new(|_| {});
        health
            .open_report_using(1, "current".into(), &wake, move |_, _| {
                Ok(ReadReport {
                    value: report(35),
                    diagnostics: vec![issue],
                })
            })
            .unwrap();
        let update = finish(&mut health);
        assert_eq!(
            update.notices.is_empty(),
            kind == ReadIssueKind::Unsupported
        );
        health
            .read_administrator_using(&wake, |_| {
                Ok(SmartReport {
                    read_errors_total: Some(19),
                    ..report(80)
                })
            })
            .unwrap();
        assert!(finish(&mut health).notices.is_empty());
        let window = health.window.as_ref().unwrap();
        assert_eq!(window.report.temperature_c, Some(35));
        assert_eq!(window.report.read_errors_total, Some(19));
        assert_eq!(window.diagnostics, [expected]);
        health.close_window();
        health
            .open_using(1, "fresh".into(), &wake, |_, _| Ok(report(36)))
            .unwrap();
        assert!(finish(&mut health).notices.is_empty());
        assert!(health.window.as_ref().unwrap().diagnostics.is_empty());
    }
}

#[test]
fn confirmed_admin_counters_survive_helper_exit_errors_and_distinct_worker_exit_errors() {
    let mut health = Health::default();
    health
        .open_using(1, "current".into(), &Wake::new(|_| {}), |_, _| {
            Ok(report(35))
        })
        .unwrap();
    assert!(finish(&mut health).notices.is_empty());
    let (wake, returned, release) = held_wake(true);
    health
        .start_administrator_using(&wake, |_| crate::winhelper::Completion {
            result: Ok(SmartReport {
                read_errors_total: Some(19),
                ..report(80)
            }),
            exit_error: Some("helper exited with code 7".into()),
        })
        .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    drop(release);
    let update = finish(&mut health);
    assert!(update.administrator_failed);
    let window = health.window.as_ref().unwrap();
    assert!(window.admin_done);
    assert_eq!(window.report.temperature_c, Some(35));
    assert_eq!(window.report.read_errors_total, Some(19));
    let error = window.error.as_ref().unwrap();
    assert!(error.contains("helper exited with code 7"));
    assert!(error.contains("late health wake failed"));
}

#[test]
fn closing_reopening_and_refreshing_the_same_disk_cannot_accept_an_old_native_report() {
    let mut health = Health::default();
    let (wake, returned, release) = held_wake(false);
    health
        .open_using(1, "old".into(), &wake, |disk, _| {
            assert_eq!(disk, 1);
            Ok(report(80))
        })
        .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    assert!(health.poll().notices.is_empty());
    assert!(health.native_running());
    assert!(health.window.as_ref().unwrap().report.is_empty());
    health.close_window();
    health
        .open_using(1, "refreshed".into(), &Wake::new(|_| {}), |_, _| {
            Ok(report(40))
        })
        .unwrap();
    health
        .open_using(1, "fresh".into(), &Wake::new(|_| {}), |_, _| Ok(report(35)))
        .unwrap();
    assert!(health.poll().notices.is_empty());
    assert_eq!(health.window.as_ref().unwrap().title, "fresh");
    assert!(health.window.as_ref().unwrap().loading);
    drop(release);
    assert!(finish(&mut health).notices.is_empty());
    let view = health.window.as_ref().unwrap();
    assert_eq!(view.disk, 1);
    assert_eq!(view.title, "fresh");
    assert_eq!(view.report.temperature_c, Some(35));
    assert!(!view.loading);
}

#[test]
fn accepted_administrator_reads_survive_close_but_do_not_enter_a_reopened_same_disk() {
    let mut health = Health::default();
    let wake = Wake::new(|_| {});
    health
        .open_using(1, "old".into(), &wake, |_, _| Ok(report(35)))
        .unwrap();
    assert!(finish(&mut health).notices.is_empty());
    let (held, returned, release) = held_wake(false);
    health
        .read_administrator_using(&held, |disk| {
            assert_eq!(disk, 1);
            Ok(SmartReport {
                read_errors_total: Some(17),
                ..report(80)
            })
        })
        .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    health.close_window();
    health
        .open_using(1, "new".into(), &wake, |_, _| Ok(report(36)))
        .unwrap();
    until(|| {
        assert!(health.poll().notices.is_empty());
        !health.native_running()
    });
    assert!(health.administrator_running());
    assert!(
        health
            .read_administrator_using(&wake, |_| panic!("The old actual-live slot was replaced"))
            .unwrap_err()
            .contains("previous")
    );
    drop(release);
    let update = finish(&mut health);
    assert!(!update.administrator_failed);
    assert_eq!(update.notices.len(), 1);
    assert!(update.notices[0].contains("old report wasn't applied"));
    let view = health.window.as_ref().unwrap();
    assert_eq!(view.report.temperature_c, Some(36));
    assert!(view.report.read_errors_total.is_none() && !view.admin_done);
}

#[test]
fn administrator_results_domain_errors_and_panics_survive_distinct_late_failures() {
    for kind in 0..3 {
        let mut health = Health::default();
        health
            .open_using(1, "current".into(), &Wake::new(|_| {}), |_, _| {
                Ok(report(35))
            })
            .unwrap();
        assert!(finish(&mut health).notices.is_empty());
        let (wake, returned, release) = held_wake(true);
        health
            .read_administrator_using(&wake, move |_| match kind {
                0 => Ok(SmartReport {
                    read_errors_total: Some(7),
                    ..report(80)
                }),
                1 => Err("administrator domain failure".into()),
                _ => panic!("administrator failed before reporting"),
            })
            .unwrap();
        returned.recv_timeout(WAIT).unwrap();
        assert!(health.poll().notices.is_empty());
        assert!(health.administrator_running());
        assert!(health.window.as_ref().unwrap().admin_loading);
        drop(release);
        let update = finish(&mut health);
        assert!(update.administrator_failed);
        let view = health.window.as_ref().unwrap();
        assert!(!view.admin_loading);
        assert_eq!(view.admin_done, kind == 0);
        assert_eq!(view.report.temperature_c, Some(35));
        let error = view.error.as_ref().unwrap();
        assert!(error.contains("late health wake failed"));
        match kind {
            0 => assert_eq!(view.report.read_errors_total, Some(7)),
            1 => assert!(error.contains("administrator domain failure")),
            _ => assert!(error.contains("administrator failed before reporting")),
        }
        assert!(health.poll().notices.is_empty());
    }
}

#[test]
fn normal_close_cancels_native_reads_but_keep_running_retains_the_accepted_admin_target() {
    let mut health = Health::default();
    let wake = Wake::new(|_| {});
    let (started, read) = mpsc::channel();
    health
        .open_using(1, "current".into(), &wake, move |_, cancel| {
            started.send(()).unwrap();
            until(|| cancel.is_cancelled());
            Ok(report(80))
        })
        .unwrap();
    read.recv_timeout(WAIT).unwrap();
    let (held, returned, release) = held_wake(false);
    health
        .read_administrator_using(&held, |_| {
            Ok(SmartReport {
                read_errors_total: Some(7),
                ..report(80)
            })
        })
        .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    health.block_new();
    health.cancel_reads();
    assert!(health.administrator_running());
    assert!(
        health
            .open_using(2, "blocked".into(), &wake, |_, _| {
                panic!("Closing accepted a new native request")
            })
            .is_err()
    );
    assert!(
        health
            .read_administrator_using(&wake, |_| panic!("Closing accepted another UAC request"))
            .is_err()
    );
    assert!(health.poll().notices.is_empty());
    assert!(health.resume_reads());
    assert!(!health.resume_reads());
    health
        .reload_native_using(&wake, |_, _| {
            Ok(ReadReport {
                value: report(35),
                diagnostics: Vec::new(),
            })
        })
        .unwrap();
    drop(release);
    let update = finish(&mut health);
    assert!(update.notices.is_empty() && !update.administrator_failed);
    let view = health.window.as_ref().unwrap();
    assert_eq!(view.disk, 1);
    assert_eq!(view.report.temperature_c, Some(35));
    assert_eq!(view.report.read_errors_total, Some(7));
    assert!(view.admin_done && !view.loading && !view.admin_loading);
}

#[test]
fn current_and_retired_native_failures_finish_explicitly_and_a_new_read_can_recover() {
    for retire in [false, true] {
        let mut health = Health::default();
        let (wake, returned, release) = held_wake(true);
        health
            .open_using(1, "old".into(), &wake, |_, _| Ok(report(80)))
            .unwrap();
        returned.recv_timeout(WAIT).unwrap();
        if retire {
            health.close_window();
        }
        assert!(health.poll().notices.is_empty());
        drop(release);
        let update = finish(&mut health);
        assert_eq!(update.notices.len(), 1);
        assert!(update.notices[0].contains("late health wake failed"));
        assert_eq!(update.notices[0].contains("retired"), retire);
        if let Some(window) = &health.window {
            assert!(!window.loading && window.error.is_some());
        }
        health
            .open_using(1, "missing".into(), &Wake::new(|_| {}), |_, _| {
                Err("native health unavailable".into())
            })
            .unwrap();
        let update = finish(&mut health);
        assert_eq!(update.notices.len(), 1);
        assert!(
            health
                .window
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("native health unavailable")
        );
        health
            .open_using(1, "recovered".into(), &Wake::new(|_| {}), |_, _| {
                Ok(report(35))
            })
            .unwrap();
        assert!(finish(&mut health).notices.is_empty());
        let window = health.window.as_ref().unwrap();
        assert_eq!(window.report.temperature_c, Some(35));
        assert!(window.error.is_none());
    }
}
