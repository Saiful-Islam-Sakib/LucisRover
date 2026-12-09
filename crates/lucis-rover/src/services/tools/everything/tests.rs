use super::*;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn info() -> Info {
    Info {
        version: "1.5.0".into(),
        db_loaded: true,
    }
}

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn held_wake(fail: bool) -> (Wake, Receiver<()>, Sender<()>) {
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let held = AtomicBool::new(false);
    (
        Wake::new(move |delay| {
            if delay.is_zero()
                && thread::current()
                    .name()
                    .is_some_and(|name| name.starts_with("lucis-everything-status-"))
                && !held.swap(true, Ordering::AcqRel)
            {
                ready.send(()).unwrap();
                released.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                assert!(!fail, "late Everything status wake failure");
            }
        }),
        waiting,
        release,
    )
}

fn finish(status: &mut Status, wake: &Wake, allowed: bool, now: Instant) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(status.poll_at(wake, allowed, now));
        if !status.is_running() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Everything status did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn status_waits_for_actual_exit_without_overlapping_or_sharing_snapshots() {
    let (wake, ready, release) = held_wake(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut status = Status::with_read(Arc::new(move |_| {
        seen.fetch_add(1, Ordering::AcqRel);
        Ok(ReadStatus::Ready(Some(info())))
    }));
    let now = Instant::now();
    status.set_wanted(true, &wake);
    assert!(status.poll_at(&wake, true, now).is_empty());
    ready.recv_timeout(TIMEOUT).unwrap();
    for _ in 0..4 {
        status.set_wanted(true, &wake);
        assert!(status.poll_at(&wake, true, now).is_empty());
        assert!(status.is_running() && !status.checked && status.info.is_none());
    }
    assert_eq!(calls.load(Ordering::Acquire), 1);
    let other_wake = super::tests::wake();
    let mut other = Status::with_read(Arc::new(|_| Ok(ReadStatus::Ready(None))));
    other.set_wanted(true, &other_wake);
    assert!(finish(&mut other, &other_wake, true, now).is_empty());
    assert!(other.checked && other.info.is_none());
    assert!(!status.checked, "Separate owners shared cached status");
    release.send(()).unwrap();
    assert!(finish(&mut status, &wake, true, now).is_empty());
    assert_eq!(status.info, Some(info()));
    assert!(
        status
            .poll_at(&wake, true, now + REFRESH - Duration::from_millis(1))
            .is_empty()
    );
    assert!(!status.is_running());
    assert_eq!(calls.load(Ordering::Acquire), 1);
}

#[test]
fn hidden_reads_retain_the_slot_and_reopening_rejects_old_output() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let mut status = Status::with_read(Arc::new(move |cancel| {
        if seen.fetch_add(1, Ordering::AcqRel) == 0 {
            ready.send(()).unwrap();
            released.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(cancel.is_cancelled());
            Ok(ReadStatus::Ready(Some(info())))
        } else {
            Ok(ReadStatus::Ready(None))
        }
    }));
    let wake = wake();
    let now = Instant::now();
    status.set_wanted(true, &wake);
    status.poll_at(&wake, true, now);
    waiting.recv_timeout(TIMEOUT).unwrap();
    status.set_wanted(false, &wake);
    assert!(status.poll_at(&wake, false, now).is_empty());
    assert!(status.is_running());
    status.set_wanted(true, &wake);
    for _ in 0..4 {
        assert!(status.poll_at(&wake, true, now).is_empty());
        assert!(status.is_running() && !status.checked);
    }
    assert_eq!(calls.load(Ordering::Acquire), 1);
    release.send(()).unwrap();
    assert!(finish(&mut status, &wake, true, now).is_empty());
    assert!(status.checked && status.info.is_none());
    assert_eq!(calls.load(Ordering::Acquire), 2);
}

#[test]
fn failed_refresh_keeps_last_status_backs_off_and_does_not_repeat_notices() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut status = Status::with_read(Arc::new(move |_| {
        match seen.fetch_add(1, Ordering::AcqRel) {
            0 => Ok(ReadStatus::Ready(Some(info()))),
            1 | 2 => Err("database status IPC timed out".into()),
            _ => Ok(ReadStatus::Ready(None)),
        }
    }));
    let wake = wake();
    let now = Instant::now();
    status.set_wanted(true, &wake);
    assert!(finish(&mut status, &wake, true, now).is_empty());
    let notices = finish(&mut status, &wake, true, now + REFRESH);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("database status IPC timed out"));
    assert_eq!(status.info, Some(info()));
    assert!(status.checked && status.error.is_some());
    assert!(finish(&mut status, &wake, true, now + REFRESH * 2).is_empty());
    assert_eq!(status.info, Some(info()));
    assert!(finish(&mut status, &wake, true, now + REFRESH * 3).is_empty());
    assert!(status.checked && status.info.is_none() && status.error.is_none());
    assert_eq!(calls.load(Ordering::Acquire), 4);
}

#[test]
fn known_status_and_retired_native_errors_survive_late_wake_failure() {
    let (wake, ready, release) = held_wake(true);
    let mut status = Status::with_read(Arc::new(|_| Ok(ReadStatus::Ready(Some(info())))));
    let now = Instant::now();
    status.set_wanted(true, &wake);
    status.poll_at(&wake, true, now);
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(!status.checked);
    release.send(()).unwrap();
    let notices = finish(&mut status, &wake, true, now);
    assert_eq!(status.info, Some(info()));
    assert!(notices[0].contains("late Everything status wake failure"));

    let (wake, ready, release) = held_wake(true);
    let mut retired = Status::with_read(Arc::new(|_| Err("native status source failed".into())));
    retired.set_wanted(true, &wake);
    retired.poll_at(&wake, true, now);
    ready.recv_timeout(TIMEOUT).unwrap();
    retired.set_wanted(false, &wake);
    assert!(retired.poll_at(&wake, false, now).is_empty());
    assert!(retired.is_running());
    release.send(()).unwrap();
    let notices = finish(&mut retired, &wake, false, now);
    let error = retired.error.as_deref().unwrap();
    assert!(error.contains("earlier Everything"));
    assert!(error.contains("native status source failed"));
    assert!(error.contains("late Everything status wake failure"));
    assert_eq!(notices.len(), 1);
    assert!(!retired.checked && retired.info.is_none());
}
