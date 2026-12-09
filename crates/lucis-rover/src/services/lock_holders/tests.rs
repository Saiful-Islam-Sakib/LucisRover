use super::*;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

const WAIT: Duration = Duration::from_secs(10);

fn request() -> Request {
    Request {
        job: 41,
        path: PathBuf::from(r"C:\owned\original.txt"),
    }
}

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn reviewed(
    close: impl Fn(bool) -> Result<CloseReport, String> + Send + Sync + 'static,
) -> Reviewed {
    Reviewed {
        labels: vec!["owned editor".into()],
        pids: vec![77],
        close: Box::new(close),
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "Program request did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish(programs: &mut Programs) -> Update {
    let mut result = Update::default();
    until(|| {
        let update = programs.poll();
        result.completed = result.completed.take().or(update.completed);
        result.failed |= update.failed;
        result.notices.extend(update.notices);
        !programs.is_busy()
    });
    result
}

fn prepare(programs: &mut Programs, review: Reviewed) {
    programs
        .review_using(request(), &wake(), |_| Ok(review))
        .unwrap();
    let update = finish(programs);
    assert!(!update.failed, "{:?}", update.notices);
    assert!(programs.can_confirm());
}

struct Release(mpsc::SyncSender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn held_wake(
    name: &'static str,
    failure: Option<&'static str>,
) -> (Wake, mpsc::Receiver<()>, Release) {
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let wake = Wake::new(move |delay| {
        if delay.is_zero()
            && thread::current()
                .name()
                .is_some_and(|thread| thread.starts_with(name))
        {
            ready.send(()).unwrap();
            released.lock().unwrap().recv_timeout(WAIT).unwrap();
            if let Some(failure) = failure {
                panic!("{failure}");
            }
        }
    });
    (wake, waiting, Release(release))
}

#[test]
fn review_waits_for_actual_exit_before_confirmation_and_cannot_overlap() {
    let (wake, waiting, release) = held_wake("lucis-lock-holder-review-", None);
    let mut programs = Programs::default();
    programs
        .review_using(request(), &wake, |_| Ok(reviewed(|_| unreachable!())))
        .unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    assert!(programs.poll().completed.is_none());
    assert!(programs.is_reading() && !programs.can_confirm());
    let replacement = Request {
        job: 42,
        path: PathBuf::from(r"C:\owned\replacement.txt"),
    };
    assert!(
        programs
            .review_using(replacement, &wake, |_| unreachable!())
            .is_err()
    );
    assert_eq!(programs.request(), Some(&request()));
    assert!(programs.confirm(true, &wake).is_err());
    drop(release);
    assert!(!finish(&mut programs).failed);
    assert!(programs.can_confirm());
}

#[test]
fn accepted_close_survives_shutdown_keep_running_and_late_exit_without_replacement() {
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let mut programs = Programs::default();
    prepare(
        &mut programs,
        reviewed(move |force| {
            assert!(force);
            called.fetch_add(1, Ordering::AcqRel);
            Ok(CloseReport {
                stopped: 1,
                error: None,
            })
        }),
    );
    programs.block_new();
    assert!(programs.confirm(true, &wake()).is_err());
    assert_eq!(calls.load(Ordering::Acquire), 0);
    programs.keep_running();
    let (wake, waiting, release) = held_wake("lucis-lock-holder-close-", None);
    programs.confirm(true, &wake).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    programs.shutdown();
    programs.keep_running();
    assert!(programs.poll().completed.is_none());
    assert!(programs.is_closing() && programs.report().is_none());
    assert_eq!(programs.labels(), &["owned editor"]);
    assert!(programs.dismiss().is_err());
    assert!(programs.confirm(false, &wake).is_err());
    assert!(
        programs
            .review_using(request(), &wake, |_| unreachable!())
            .is_err()
    );
    drop(release);
    let update = finish(&mut programs);
    assert_eq!(update.completed, Some(request()));
    assert!(!update.failed);
    assert_eq!(programs.report().unwrap().stopped, 1);
    assert_eq!(calls.load(Ordering::Acquire), 1);
    assert!(!programs.can_confirm());
}

#[test]
fn partial_program_effects_and_late_wake_errors_are_retained_without_retry() {
    let mut programs = Programs::default();
    prepare(
        &mut programs,
        reviewed(|_| {
            Ok(CloseReport {
                stopped: 1,
                error: Some("second program refused".into()),
            })
        }),
    );
    let (wake, waiting, release) =
        held_wake("lucis-lock-holder-close-", Some("late close wake failed"));
    programs.confirm(false, &wake).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    assert!(programs.poll().completed.is_none());
    drop(release);
    let update = finish(&mut programs);
    assert!(update.failed && update.completed.is_none());
    assert_eq!(programs.report().unwrap().stopped, 1);
    assert!(programs.error().unwrap().contains("second program refused"));
    assert!(programs.error().unwrap().contains("late close wake failed"));
    assert!(!programs.can_confirm());
    assert!(programs.poll().completed.is_none());
}

#[test]
fn known_success_with_a_late_failure_is_not_mistaken_for_an_automatic_retry() {
    let mut programs = Programs::default();
    prepare(
        &mut programs,
        reviewed(|_| {
            Ok(CloseReport {
                stopped: 2,
                error: None,
            })
        }),
    );
    let (wake, waiting, release) = held_wake(
        "lucis-lock-holder-close-",
        Some("late successful close failed"),
    );
    programs.confirm(false, &wake).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    drop(release);
    let update = finish(&mut programs);
    assert!(update.failed && update.completed.is_none());
    assert_eq!(programs.report().unwrap().stopped, 2);
    assert!(
        programs
            .error()
            .unwrap()
            .contains("late successful close failed")
    );
}

#[test]
fn missing_program_acknowledgment_retains_uncertain_effects_and_never_replays() {
    let effect = Arc::new(AtomicBool::new(false));
    let started = effect.clone();
    let mut programs = Programs::default();
    prepare(
        &mut programs,
        reviewed(move |_| {
            started.store(true, Ordering::Release);
            panic!("injected missing close acknowledgment");
        }),
    );
    programs.confirm(false, &wake()).unwrap();
    let update = finish(&mut programs);
    assert!(effect.load(Ordering::Acquire));
    assert!(update.failed && update.completed.is_none());
    assert!(programs.report().is_none());
    assert!(
        programs
            .error()
            .unwrap()
            .contains("may have partial effects")
    );
    assert!(programs.confirm(true, &wake()).is_err());
    assert!(programs.poll().completed.is_none());
}

#[test]
fn cancelled_reviews_stay_cancelled_after_keep_running_and_preserve_real_late_failures() {
    for late in [None, Some("late cancelled review failed")] {
        let (wake, waiting, release) = held_wake("lucis-lock-holder-review-", late);
        let mut programs = Programs::default();
        programs
            .review_using(request(), &wake, |_| Ok(reviewed(|_| unreachable!())))
            .unwrap();
        waiting.recv_timeout(WAIT).unwrap();
        programs.shutdown();
        programs.keep_running();
        assert!(programs.reopen().is_err());
        assert!(programs.poll().completed.is_none());
        drop(release);
        let update = finish(&mut programs);
        assert!(!programs.visible() && !programs.can_confirm());
        assert!(programs.labels().is_empty());
        assert_eq!(update.failed, late.is_some());
        if let Some(late) = late {
            assert!(programs.error().unwrap().contains(late));
        } else {
            assert!(programs.error().is_none());
        }
    }
    let mut programs = Programs::default();
    programs
        .review_using(request(), &wake(), |_| Err(LookupError::Cancelled))
        .unwrap();
    assert!(!finish(&mut programs).failed);
    assert!(!programs.can_confirm() && programs.error().is_none());
    programs
        .review_using(request(), &wake(), |_| {
            Err("native lookup unavailable".into())
        })
        .unwrap();
    let update = finish(&mut programs);
    assert!(update.failed);
    assert!(
        programs
            .error()
            .unwrap()
            .contains("native lookup unavailable")
    );
}
