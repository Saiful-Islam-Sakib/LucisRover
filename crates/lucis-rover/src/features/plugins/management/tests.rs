use super::super::tests::{Fixture, TIMEOUT, held_wake};
use super::*;
use std::{
    thread,
    time::{Duration, Instant},
};

fn finish(state: &mut PluginState) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(update) = state.poll_management() {
            assert!(!state.management_running());
            return update;
        }
        assert!(Instant::now() < deadline, "Plugin management did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn assert_sample(root: &std::path::Path, id: &str) {
    for (_, name, bytes) in SAMPLES.iter().filter(|sample| sample.0 == id) {
        assert_eq!(std::fs::read(root.join(id).join(name)).unwrap(), *bytes);
    }
}

#[test]
fn accepted_installation_keeps_original_intent_custom_samples_and_confirmed_receipts_until_exit() {
    for late_failure in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.0.join("plugins");
        let custom = root.join("copy-sha256");
        std::fs::create_dir_all(&custom).unwrap();
        std::fs::write(custom.join("hash.ps1"), b"owned custom script").unwrap();
        let mut request = Request {
            kind: Kind::Samples,
            root: root.clone(),
        };
        let mut state = PluginState::default();
        let (wake, ready, release) = held_wake(late_failure);
        state.start_management(request.clone(), &wake).unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        request.root = fixture.0.join("other");
        request.kind = Kind::Folder { side: 1 };
        assert!(state.poll_management().is_none());
        assert!(
            state
                .action_admission()
                .unwrap_err()
                .contains("installation")
        );
        state.block_actions();
        assert!(
            state
                .start_management_using(request.clone(), |_, _| {
                    panic!("Closing accepted another plugin request")
                })
                .unwrap_err()
                .contains("Keep running")
        );
        state.resume_actions();
        assert!(
            state
                .start_management_using(request.clone(), |_, _| {
                    panic!("A live installation was replaced")
                })
                .unwrap_err()
                .contains("installation")
        );
        release.send(()).unwrap();
        let update = finish(&mut state);
        assert_eq!(update.failed, late_failure);
        assert!(update.folder.is_none());
        assert_eq!(update.report.installed.len(), 4);
        assert_eq!(update.report.preserved, ["copy-sha256"]);
        assert!(!update.report.installed.iter().any(|id| id == "copy-sha256"));
        for id in update.report.installed {
            assert_sample(&root, &id);
        }
        assert_eq!(
            std::fs::read(custom.join("hash.ps1")).unwrap(),
            b"owned custom script"
        );
        assert!(!request.root.exists());
        if late_failure {
            let error = state.management_error().unwrap();
            assert!(error.contains("late plugin worker wake failure"));
            assert!(!error.contains("without a final acknowledgment"));
        } else {
            assert!(state.management_error().is_none());
        }
        assert!(state.poll_management().is_none() && state.action_admission().is_ok());
    }
}

#[test]
fn completed_package_receipts_survive_a_later_panic_without_enabling_or_replaying_unconfirmed_work()
{
    let fixture = Fixture::new();
    let root = fixture.0.join("plugins");
    let mut state = PluginState::default();
    state
        .start_management_using(
            Request {
                kind: Kind::Samples,
                root: root.clone(),
            },
            |request, receipts| {
                let root = request.root.clone();
                tasks::spawn(
                    "plugin-management",
                    &Wake::new(|_| {}),
                    CancelToken::default(),
                    move || {
                        Completed::Samples(install_samples_in(&root, |report| {
                            receipts.send(report.clone()).unwrap();
                            panic!("lost terminal acknowledgment after completed package");
                        }))
                    },
                )
            },
        )
        .unwrap();
    let update = finish(&mut state);
    assert!(update.failed && update.folder.is_none());
    assert_eq!(update.report.installed, ["image-size"]);
    assert_sample(&root, "image-size");
    assert!(!root.join("hex-view").exists());
    let error = state.management_error().unwrap();
    assert!(
        error.contains("lost terminal acknowledgment")
            && error.contains("not be replayed automatically")
    );
    assert!(state.poll_management().is_none());
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn terminal_partial_reports_and_late_failures_keep_confirmed_packages_even_without_a_queued_receipt()
 {
    let fixture = Fixture::new();
    let root = fixture.0.join("plugins");
    let mut state = PluginState::default();
    let (wake, ready, release) = held_wake(true);
    state
        .start_management_using(
            Request {
                kind: Kind::Samples,
                root: root.clone(),
            },
            |request, _| {
                let root = request.root.clone();
                tasks::spawn(
                    "plugin-management",
                    &wake,
                    CancelToken::default(),
                    move || {
                        Completed::Samples(install_samples_in(&root, |_| {
                            Err("injected receipt failure".into())
                        }))
                    },
                )
            },
        )
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(state.poll_management().is_none());
    release.send(()).unwrap();
    let update = finish(&mut state);
    assert!(update.failed);
    assert_eq!(update.report.installed, ["image-size"]);
    assert_sample(&root, "image-size");
    assert!(!root.join("hex-view").exists());
    let error = state.management_error().unwrap();
    assert!(
        error.contains("injected receipt failure")
            && error.contains("late plugin worker wake failure")
    );
    assert!(!error.contains("without a final acknowledgment"));
}

#[test]
fn folder_requests_keep_the_original_side_and_wait_through_close_without_cancelling_or_false_navigation()
 {
    for invalid in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.0.join("plugins");
        if invalid {
            std::fs::write(&root, b"owned collision").unwrap();
        }
        let mut state = PluginState::default();
        let control = CancelToken::default();
        let (wake, ready, release) = held_wake(false);
        state
            .start_management_using(
                Request {
                    kind: Kind::Folder { side: 1 },
                    root: root.clone(),
                },
                |request, receipts| {
                    let request = request.clone();
                    tasks::spawn("plugin-management", &wake, control.clone(), move || {
                        request.perform(receipts)
                    })
                },
            )
            .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        state.block_actions();
        assert!(!control.is_cancelled() && state.poll_management().is_none());
        state.resume_actions();
        assert!(
            state
                .scan(Some(root.clone()), true, &Wake::new(|_| {}))
                .is_err()
        );
        release.send(()).unwrap();
        let update = finish(&mut state);
        assert_eq!(update.failed, invalid);
        if invalid {
            assert!(update.folder.is_none());
            assert!(
                state
                    .management_error()
                    .unwrap()
                    .contains("Couldn't create")
            );
            assert_eq!(std::fs::read(root).unwrap(), b"owned collision");
        } else {
            assert_eq!(update.folder, Some((1, root.clone())));
            assert!(root.is_dir());
        }
    }
}

#[test]
fn spawn_failure_accepts_no_mutation_and_manual_retry_clears_the_error() {
    let fixture = Fixture::new();
    let root = fixture.0.join("plugins");
    let request = Request {
        kind: Kind::Folder { side: 0 },
        root: root.clone(),
    };
    let mut state = PluginState::default();
    let error = state
        .start_management_using(request.clone(), |_, _| {
            Err(TaskError::Spawn {
                name: "plugin-management".into(),
                error: std::io::Error::other("injected plugin management spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected plugin management spawn failure"));
    assert_eq!(state.management_error(), Some(error.as_str()));
    assert!(!state.actions_running() && !root.exists());
    state.start_management(request, &Wake::new(|_| {})).unwrap();
    assert!(state.management_error().is_none());
    assert!(!finish(&mut state).failed && root.is_dir());
}
