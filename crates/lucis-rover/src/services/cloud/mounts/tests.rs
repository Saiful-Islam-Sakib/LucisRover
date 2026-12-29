use super::*;
use std::{
    io,
    sync::{Barrier, mpsc},
    thread,
    time::Instant,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn owner() -> Mounts {
    Mounts::new(&Wake::new(|_| {}))
}

fn finish(owner: &mut Mounts) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    let mut result = Update::default();
    loop {
        let update = owner.poll();
        result.failed |= update.failed;
        result.notices.extend(update.notices);
        if !owner.is_busy() {
            return result;
        }
        assert!(Instant::now() < deadline, "Cloud mount task did not exit");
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
fn close_keep_running_and_late_failure_preserve_actual_exit_and_ignore_queued_connection() {
    let barrier = Arc::new(Barrier::new(2));
    let held = barrier.clone();
    let (ready, waiting) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-mount-"))
        {
            ready.send(()).unwrap();
            held.wait();
            panic!("injected late mount wake failure");
        }
    });
    let mut owner = Mounts::new(&wake);
    let service = Cloud::default();
    owner
        .connect_using(&service, "owned", None, |permit, control, updates, wake| {
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                control.process_started(77);
                updates
                    .send(Status::On(crate::cloud::drive_root('Z')))
                    .unwrap();
                Ok(Ended::Stopped)
            })
        })
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    let release = Release(barrier);
    owner.begin_shutdown(false);
    owner.keep_running();
    assert!(owner.poll().notices.is_empty());
    assert!(owner.is_busy());
    assert!(owner.ensure_programs_can_close(&[77]).is_err());
    assert_eq!(owner.status("owned"), Status::Disconnecting);
    assert!(service.pause_configuration().is_err());
    assert!(
        owner
            .connect_using(&service, "owned", None, |_, _, _, _| panic!(
                "The retained mount was replaced"
            ))
            .is_err()
    );
    drop(release);
    let update = finish(&mut owner);
    assert!(update.failed);
    assert!(update.notices[0].contains("injected late mount wake failure"));
    assert_eq!(owner.status("owned"), Status::Off);
    owner.ensure_programs_can_close(&[77]).unwrap();
    service.pause_configuration().unwrap();
}

fn wait_stop(control: &Control) {
    let deadline = Instant::now() + TIMEOUT;
    while !control.take_stop() {
        assert!(
            Instant::now() < deadline,
            "Owned stop request did not arrive"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn stop_failure_retains_close_ownership_and_requires_a_new_explicit_retry() {
    let mut owner = owner();
    let service = Cloud::default();
    let (ready, waiting) = mpsc::channel();
    owner
        .connect_using(&service, "owned", None, |permit, control, updates, wake| {
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                wait_stop(&control);
                updates
                    .send(Status::Error("injected stop is unconfirmed".into()))
                    .unwrap();
                ready.send(()).unwrap();
                wait_stop(&control);
                Ok(Ended::Stopped)
            })
        })
        .unwrap();
    owner.begin_shutdown(false);
    waiting.recv_timeout(TIMEOUT).unwrap();
    let update = owner.poll();
    assert!(update.failed);
    assert_eq!(
        owner.status("owned"),
        Status::Error("injected stop is unconfirmed".into())
    );
    assert!(owner.is_busy() && owner.retained("owned"));
    assert_eq!(
        owner.disconnect_problem(),
        Some("injected stop is unconfirmed")
    );
    assert!(service.pause_configuration().is_err());
    owner.begin_shutdown(false);
    assert!(
        !owner.pending["owned"].control.stop_requested(),
        "Repeated close polling must not retry a failed stop"
    );
    owner.keep_running();
    assert!(owner.is_busy());
    owner.disconnect("owned").unwrap();
    assert!(!finish(&mut owner).failed);
    assert_eq!(owner.status("owned"), Status::Off);
    assert_eq!(owner.disconnect_problem(), None);
    service.pause_configuration().unwrap();
}

#[test]
fn spawn_failure_releases_only_the_unstarted_admission_and_can_be_retried() {
    let mut owner = owner();
    let service = Cloud::default();
    let error = owner
        .connect_using(&service, "owned", None, |_, _, _, _| {
            Err(TaskError::Spawn {
                name: "cloud-mount".into(),
                error: io::Error::other("injected spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected spawn failure"));
    assert!(!owner.is_busy());
    service.pause_configuration().unwrap();
    service.resume_connections().unwrap();
    owner
        .connect_using(&service, "owned", None, |permit, _, _, wake| {
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                Ok(Ended::Stopped)
            })
        })
        .unwrap();
    assert!(!finish(&mut owner).failed);
    assert_eq!(owner.status("owned"), Status::Off);
}

#[test]
fn missing_outcomes_report_unconfirmed_uploads_instead_of_successful_disconnect() {
    let mut owner = owner();
    let service = Cloud::default();
    owner
        .connect_using(&service, "owned", None, |permit, _, _, wake| {
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                panic!("injected mount worker failure");
            })
        })
        .unwrap();
    let update = finish(&mut owner);
    assert!(update.failed);
    let Status::Error(error) = owner.status("owned") else {
        panic!("An unknown mount outcome was reported as disconnected");
    };
    assert!(error.contains("injected mount worker failure"));
    assert!(error.contains("pending uploads are unconfirmed"));
    assert!(error.contains("cached data was not removed"));
}

#[test]
fn program_closing_protects_original_cloud_processes_through_actual_task_exit() {
    struct Signal(mpsc::SyncSender<()>);

    impl Drop for Signal {
        fn drop(&mut self) {
            let _ = self.0.try_send(());
        }
    }

    let mut owner = owner();
    let service = Cloud::default();
    let (release, released) = mpsc::sync_channel(1);
    let mut retained = None;
    owner
        .connect_using(&service, "owned", None, |permit, control, _, wake| {
            retained = Some(control);
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                released.recv_timeout(TIMEOUT).unwrap();
                Ok(Ended::Stopped)
            })
        })
        .unwrap();
    let release = Signal(release);
    let control = retained.unwrap();
    assert!(owner.ensure_programs_can_close(&[77]).is_err());
    control.process_started(77);
    assert!(owner.ensure_programs_can_close(&[77]).is_err());
    owner.ensure_programs_can_close(&[78]).unwrap();
    owner.begin_shutdown(false);
    owner.keep_running();
    assert!(owner.ensure_programs_can_close(&[77]).is_err());
    drop(release);
    assert!(!finish(&mut owner).failed);
    owner.ensure_programs_can_close(&[77]).unwrap();
}

#[test]
fn kept_drives_do_not_block_closing_and_are_returned_when_closing_is_cancelled() {
    let mut owner = owner();
    let service = Cloud::default();
    owner
        .connect_using(&service, "kept", None, |permit, control, updates, wake| {
            tasks::spawn("cloud-mount", wake, CancelToken::default(), move || {
                let _permit = permit;
                control.process_started(77);
                updates
                    .send(Status::On(crate::cloud::drive_root('Z')))
                    .unwrap();
                while !control.take_release() {
                    thread::sleep(Duration::from_millis(1));
                }
                Ok(Ended::Released)
            })
        })
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !matches!(owner.status("kept"), Status::On(_)) {
        owner.poll();
        assert!(Instant::now() < deadline, "The drive did not connect");
        thread::sleep(Duration::from_millis(1));
    }
    assert!(owner.blocks_close(false));
    assert!(!owner.blocks_close(true));
    owner.begin_shutdown(true);
    assert!(!finish(&mut owner).failed);
    assert_eq!(owner.status("kept"), Status::Off);
    assert!(!owner.can_force("kept"));
    assert_eq!(owner.keep_running(), vec!["kept".to_owned()]);
    assert!(owner.keep_running().is_empty());
}
