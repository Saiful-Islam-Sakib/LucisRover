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
    released: AtomicBool,
    killed: AtomicBool,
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

    fn root(&self) -> std::path::PathBuf {
        crate::cloud::drive_root('Z')
    }

    fn release(&mut self) -> Result<(), String> {
        self.state.released.store(true, Ordering::Release);
        Ok(())
    }

    fn kill(&mut self) -> Result<(), String> {
        self.state.killed.store(true, Ordering::Release);
        self.state.stopped.store(true, Ordering::Release);
        Ok(())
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
        folder: None,
        automount: false,
        read_only: true,
    };
    let command = mount_command(
        &rc,
        &conn,
        &Target::Letter('Z'),
        PathBuf::from(r"C:\owned\cache. "),
    )
    .unwrap();
    let args: Vec<_> = command.get_args().collect();
    assert!(args.contains(&std::ffi::OsStr::new("Z:")));
    assert!(args.contains(&std::ffi::OsStr::new("--network-mode")));
    let folder = PathBuf::from(r"C:\owned\Cloud drives\Owned test");
    let at_folder = mount_command(
        &rc,
        &conn,
        &Target::Folder(folder.clone()),
        PathBuf::from(r"C:\owned\cache"),
    )
    .unwrap();
    let folder_args: Vec<_> = at_folder.get_args().collect();
    // Network mode and volume names work only with drive letters.
    assert!(folder_args.contains(&folder.as_os_str()));
    assert!(
        !folder_args
            .iter()
            .any(|a| *a == "--network-mode" || *a == "--volname" || *a == "Z:")
    );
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
        let error = mount_command(&rc, &conn, &Target::Letter('Z'), cache).unwrap_err();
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
        Status::On(crate::cloud::drive_root('Z'))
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
        Status::On(crate::cloud::drive_root('Z'))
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

#[test]
fn a_mount_folder_must_be_new_or_empty_and_its_parent_is_created() {
    struct Owned(PathBuf);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root =
        Owned(std::env::temp_dir().join(format!("lucis-mount-folder-{}", std::process::id())));
    let target = root.0.join("Cloud drives").join("Files");
    prepare_folder(&target).unwrap();
    assert!(root.0.join("Cloud drives").is_dir() && !target.exists());
    std::fs::create_dir(&target).unwrap();
    prepare_folder(&target).unwrap();
    assert!(
        !target.exists(),
        "an empty leftover folder is removed for rclone"
    );
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("kept.txt"), b"x").unwrap();
    assert!(
        prepare_folder(&target)
            .unwrap_err()
            .contains("already has files")
    );
    assert!(target.join("kept.txt").exists());
    assert!(prepare_folder(std::path::Path::new("relative")).is_err());
}

#[test]
fn a_kept_drive_is_released_without_stopping_and_force_ends_a_draining_one() {
    let state = Arc::new(State::default());
    let fake = |state: &Arc<State>| Fake {
        state: state.clone(),
        ready_error: false,
        visible: true,
    };
    let (control, updates, mut task) = start(fake(&state), Duration::from_secs(45));
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On(_)
    ));
    control.release();
    assert_eq!(finish(&mut task), Ok(Ended::Released));
    assert!(state.released.load(Ordering::Acquire));
    assert_eq!(state.stop_calls.load(Ordering::Acquire), 0);

    let state = Arc::new(State::default());
    state.allow_stop.store(true, Ordering::Release);
    state.queued.store(3, Ordering::Release);
    let (control, updates, mut task) = start(fake(&state), Duration::from_secs(45));
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::On(_)
    ));
    control.accept_open_writers();
    control.stop();
    assert!(matches!(
        updates.recv_timeout(Duration::from_secs(10)).unwrap(),
        Status::Draining { queued: 3, .. }
    ));
    control.force();
    assert_eq!(finish(&mut task), Ok(Ended::Forced));
    assert!(state.killed.load(Ordering::Acquire));
}

#[test]
fn a_drive_that_never_appeared_is_stopped_rather_than_kept() {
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
    control.release();
    assert_eq!(finish(&mut task), Ok(Ended::Stopped));
    assert!(!state.released.load(Ordering::Acquire));
    assert!(state.writers_accepted.load(Ordering::Acquire));
}
