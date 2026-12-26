use super::*;
use crate::services::tasks::{self, Task, Wake};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver},
};

#[derive(Default)]
struct State {
    monitor_error: AtomicBool,
    hold_exit: AtomicBool,
    queued: AtomicUsize,
    stop_calls: AtomicUsize,
    allow_stop: AtomicBool,
    stopped: AtomicBool,
    dropped_running: AtomicBool,
    writers_accepted: AtomicBool,
}

struct Fake {
    state: Arc<State>,
    ready_error: bool,
    visible: bool,
}

impl Process for Fake {
    fn poll(&mut self) -> Result<Option<Exit>, String> {
        if self.state.stopped.load(Ordering::Acquire)
            && !self.state.hold_exit.load(Ordering::Acquire)
        {
            Ok(Some(Exit {
                success: true,
                message: "owned process exited zero".into(),
            }))
        } else if self.state.monitor_error.load(Ordering::Acquire) {
            Err("injected process monitoring failure".into())
        } else {
            Ok(None)
        }
    }

    fn ready(&mut self) -> Result<bool, String> {
        if self.ready_error {
            Err("injected cloud root inspection failure".into())
        } else {
            Ok(self.visible)
        }
    }

    fn stop(&mut self, accept_open_writers: bool) -> Result<control::Stop, String> {
        self.state.stop_calls.fetch_add(1, Ordering::AcqRel);
        self.state
            .writers_accepted
            .store(accept_open_writers, Ordering::Release);
        if !self.state.allow_stop.load(Ordering::Acquire) {
            return Err("injected process exit cannot be confirmed".into());
        }
        let queued = self.state.queued.load(Ordering::Acquire) as u64;
        if queued != 0 {
            return Ok(control::Stop::Pending {
                queued,
                uploading: 0,
            });
        }
        self.state.stopped.store(true, Ordering::Release);
        Ok(control::Stop::Requested)
    }

    fn letter(&self) -> char {
        'Z'
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if !self.state.stopped.load(Ordering::Acquire)
            || self.state.hold_exit.load(Ordering::Acquire)
        {
            self.state.dropped_running.store(true, Ordering::Release);
        }
    }
}

fn start(fake: Fake, timeout: Duration) -> (Control, Receiver<Status>, Task<Completion>) {
    let control = Control::default();
    let worker_control = control.clone();
    let (updates, receiver) = mpsc::sync_channel(8);
    let cancel = CancelToken::default();
    let worker_cancel = cancel.clone();
    let task = tasks::spawn("cloud-driver-test", &Wake::new(|_| {}), cancel, move || {
        drive(fake, &worker_control, &updates, &worker_cancel, timeout)
    })
    .unwrap();
    (control, receiver, task)
}

fn finish(task: &mut Task<Completion>) -> Completion {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = task.try_take() {
            return result.unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "The owned mount driver did not exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn native_cloud_cache_command_uses_the_literal_path_not_its_trimmed_alias() {
    let rc = Rc {
        exe: PathBuf::from(r"C:\owned\not-started.exe"),
        conf: PathBuf::from(r"C:\owned\not-read.conf"),
        key: String::new(),
    };
    let conn = Conn {
        id: "owned".into(),
        name: "Owned test".into(),
        kind: super::super::super::Kind::Sftp,
        values: Default::default(),
        root: String::new(),
        letter: Some('Z'),
        automount: false,
        read_only: true,
    };
    let command = mount_command(&rc, &conn, 'Z', PathBuf::from(r"C:\owned\cache. ")).unwrap();
    let args: Vec<_> = command.get_args().collect();
    let cache = args
        .windows(2)
        .find(|args| args[0] == "--cache-dir")
        .unwrap()[1];
    assert_eq!(cache, std::ffi::OsStr::new(r"\\?\C:\owned\cache. "));
    assert!(args.contains(&std::ffi::OsStr::new("--read-only")));
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    for cache in [
        PathBuf::from("Q:ambiguous"),
        PathBuf::from("owned\0alias"),
        PathBuf::from(OsString::from_wide(&[
            b'C'.into(),
            b':'.into(),
            b'\\'.into(),
            0xd800,
        ])),
    ] {
        let error = mount_command(&rc, &conn, 'Z', cache).unwrap_err();
        assert!(error.contains("cloud cache path"), "{error}");
    }
}

#[test]
fn failed_stop_keeps_the_same_process_without_automatic_retry_or_abandonment() {
    let state = Arc::new(State::default());
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: true,
        },
        Duration::from_secs(45),
    );
    assert_eq!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On('Z')
    );
    control.stop();
    let Status::Error(error) = updates.recv_timeout(Duration::from_secs(10)).unwrap() else {
        panic!("An unconfirmed stop was not reported");
    };
    assert!(error.contains("The drive and its cached files were kept"));
    assert!(task.try_take().is_none());
    thread::sleep(POLL + Duration::from_millis(20));
    assert_eq!(state.stop_calls.load(Ordering::Acquire), 1);
    assert!(!state.dropped_running.load(Ordering::Acquire));
    state.allow_stop.store(true, Ordering::Release);
    control.stop();
    finish(&mut task).unwrap();
    assert_eq!(state.stop_calls.load(Ordering::Acquire), 2);
    assert!(state.stopped.load(Ordering::Acquire));
    assert!(!state.dropped_running.load(Ordering::Acquire));
}

#[test]
fn a_visible_drive_accepts_open_writers_only_after_disconnect_anyway() {
    let state = Arc::new(State::default());
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: true,
        },
        Duration::from_secs(45),
    );
    assert_eq!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On('Z')
    );
    control.stop();
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::Error(_)
    ));
    assert!(!state.writers_accepted.load(Ordering::Acquire));
    state.allow_stop.store(true, Ordering::Release);
    control.accept_open_writers();
    control.stop();
    finish(&mut task).unwrap();
    assert!(state.writers_accepted.load(Ordering::Acquire));
}

#[test]
fn a_drive_that_never_appeared_stops_without_waiting_for_open_writers() {
    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    let (control, _updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: false,
        },
        Duration::from_secs(45),
    );
    control.stop();
    finish(&mut task).unwrap();
    assert!(state.writers_accepted.load(Ordering::Acquire));
}

#[test]
fn readiness_failure_remains_explicit_until_confirmed_stop_without_connected_success() {
    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: true,
            visible: false,
        },
        Duration::from_secs(45),
    );
    let Status::Error(error) = updates.recv_timeout(Duration::from_secs(10)).unwrap() else {
        panic!("A failed readiness inspection was reported as connected");
    };
    assert!(error.contains("injected cloud root inspection failure"));
    assert!(task.try_take().is_none());
    control.stop();
    finish(&mut task).unwrap();
    assert!(
        updates
            .try_iter()
            .all(|status| !matches!(status, Status::On(_)))
    );
    assert!(state.stopped.load(Ordering::Acquire));
    assert!(!state.dropped_running.load(Ordering::Acquire));
}

#[test]
fn monitoring_failure_retains_the_original_process_until_an_explicit_stop_succeeds() {
    let state = Arc::new(State::default());
    state.monitor_error.store(true, Ordering::Release);
    state.allow_stop.store(true, Ordering::Release);
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: true,
        },
        Duration::from_secs(45),
    );
    let Status::Error(error) = updates.recv_timeout(Duration::from_secs(10)).unwrap() else {
        panic!("Failed process monitoring was not reported");
    };
    assert!(error.contains("injected process monitoring failure"));
    assert!(task.try_take().is_none());
    assert!(!state.dropped_running.load(Ordering::Acquire));
    control.stop();
    finish(&mut task).unwrap();
    assert!(state.stopped.load(Ordering::Acquire));
    assert!(!state.dropped_running.load(Ordering::Acquire));
}

#[test]
fn startup_timeout_reports_failure_only_after_the_original_process_has_stopped() {
    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    let (_, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: false,
        },
        Duration::ZERO,
    );
    let error = finish(&mut task).unwrap_err();
    assert!(error.contains("didn't appear in time"));
    assert!(error.contains("not claimed uploaded"));
    assert!(
        updates
            .try_iter()
            .all(|status| !matches!(status, Status::On(_)))
    );
    assert_eq!(state.stop_calls.load(Ordering::Acquire), 1);
    assert!(state.stopped.load(Ordering::Acquire));
    assert!(!state.dropped_running.load(Ordering::Acquire));
}

#[test]
fn graceful_acknowledgment_does_not_release_an_original_process_still_exiting() {
    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    state.hold_exit.store(true, Ordering::Release);
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: true,
        },
        Duration::from_secs(45),
    );
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On(_)
    ));
    control.stop();
    assert_eq!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::Disconnecting
    );
    assert!(task.try_take().is_none());
    assert!(!state.dropped_running.load(Ordering::Acquire));
    state.hold_exit.store(false, Ordering::Release);
    finish(&mut task).unwrap();
    assert!(!state.dropped_running.load(Ordering::Acquire));
}

#[test]
fn queued_uploads_keep_the_process_owned_until_drain_and_actual_exit() {
    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    state.queued.store(1, Ordering::Release);
    let (control, updates, mut task) = start(
        Fake {
            state: state.clone(),
            ready_error: false,
            visible: true,
        },
        Duration::from_secs(45),
    );
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On(_)
    ));
    control.stop();
    assert_eq!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::Draining {
            queued: 1,
            uploading: 0
        }
    );
    assert!(task.try_take().is_none());
    assert!(!state.stopped.load(Ordering::Acquire));
    state.queued.store(0, Ordering::Release);
    finish(&mut task).unwrap();
    assert!(state.stopped.load(Ordering::Acquire));
    assert!(!state.dropped_running.load(Ordering::Acquire));
}
