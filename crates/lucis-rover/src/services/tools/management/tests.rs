use super::*;
use crate::tools::tests::{TIMEOUT, held_wake};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn installed(comps: &[Comp]) -> State {
    State {
        detected: true,
        detection_requested: true,
        info: comps
            .iter()
            .map(|&comp| {
                (
                    comp,
                    Info {
                        path: Some(format!("selected-{}.exe", comp.label()).into()),
                        version: Some("1.0.0.0".into()),
                        ..Default::default()
                    },
                )
            })
            .collect(),
        available: comps.iter().map(|&comp| (comp, "2.0".into())).collect(),
        checked: comps.iter().copied().collect(),
        checked_updates: true,
        ..Default::default()
    }
}

#[derive(Default)]
struct Fake {
    info: HashMap<Comp, Info>,
    check: Option<updates::UpdateCheck>,
    calls: Arc<Mutex<Vec<(Comp, Info)>>>,
    detections: Arc<AtomicUsize>,
    fail: Option<Comp>,
    panic: Option<Comp>,
    setting: Option<Result<bool, String>>,
}

impl Backend for Fake {
    fn detect(&mut self) -> HashMap<Comp, Info> {
        self.detections.fetch_add(1, Ordering::AcqRel);
        self.info.clone()
    }

    fn check(&mut self, _: &HashMap<Comp, Info>) -> updates::UpdateCheck {
        self.check
            .take()
            .expect("Unexpected installer update check")
    }

    fn install(&mut self, comp: Comp, info: &Info) -> Result<install::InstallOutcome, String> {
        self.calls.lock().unwrap().push((comp, info.clone()));
        assert_ne!(self.panic, Some(comp), "injected component installer panic");
        if self.fail == Some(comp) {
            Err("injected component installer failure; changes may be partial".into())
        } else {
            Ok(install::InstallOutcome {
                warnings: vec![format!("{} fixture diagnostics", comp.label())],
            })
        }
    }

    fn enable_long_paths(&mut self) -> Result<bool, String> {
        self.setting.take().expect("Unexpected registry action")
    }
}

fn start(management: &mut Management, state: &mut State, wake: &Wake, mut backend: Fake) {
    assert!(
        management
            .poll_using(state, false, wake, |request, receipts, wake| {
                tasks::spawn("component-test", wake, CancelToken::default(), move || {
                    request.perform(
                        |receipt| receipts.send(receipt).map_err(|error| error.to_string()),
                        &mut backend,
                    )
                })
            })
            .is_none()
    );
}

fn finish(management: &mut Management, state: &mut State, wake: &Wake) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(update) =
            management.poll_using(state, false, wake, |_, _, _| panic!("Installer replayed"))
        {
            assert!(!management.is_busy());
            return update;
        }
        assert!(
            Instant::now() < deadline,
            "Component installation did not exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn selected_intent_and_confirmed_receipts_survive_until_actual_exit_and_late_failure() {
    for late_failure in [false, true] {
        let mut state = installed(&[Comp::Git]);
        let selected = state.info[&Comp::Git].clone();
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::Install(Comp::Git), &state));
        state.info.get_mut(&Comp::Git).unwrap().path = Some("different-git.exe".into());
        let backend = Fake::default();
        let calls = backend.calls.clone();
        let (wake, ready, release) = held_wake(late_failure);
        start(&mut management, &mut state, &wake, backend);
        ready.recv_timeout(TIMEOUT).unwrap();
        assert!(
            management
                .poll_using(&mut state, false, &wake, |_, _, _| panic!(
                    "Overlapping installer"
                ))
                .is_none()
        );
        assert!(management.is_busy(), "A queued result is not actual exit");
        assert_eq!(*calls.lock().unwrap(), [(Comp::Git, selected)]);
        assert!(!state.available.contains_key(&Comp::Git));
        assert!(!state.checked.contains(&Comp::Git) && !state.checked_updates);
        release.send(()).unwrap();
        let update = finish(&mut management, &mut state, &wake);
        assert_eq!(update.failed, late_failure);
        assert!(update.notice.contains("Installers finished: Git"));
        assert!(update.notice.contains("Git fixture diagnostics"));
        assert!(!update.notice.contains("unconfirmed"));
        if late_failure {
            assert!(update.notice.contains("late component worker wake failure"));
        }
    }
}

#[test]
fn completed_prefix_and_unattempted_targets_survive_later_domain_failure_or_panic() {
    for panic in [false, true] {
        let mut state = installed(&[Comp::Rclone, Comp::WinFsp, Comp::Git]);
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::UpdateAll, &state));
        let backend = Fake {
            fail: (!panic).then_some(Comp::WinFsp),
            panic: panic.then_some(Comp::WinFsp),
            ..Default::default()
        };
        let calls = backend.calls.clone();
        let wake = Wake::new(|_| {});
        start(&mut management, &mut state, &wake, backend);
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .map(|(comp, _)| *comp)
                .collect::<Vec<_>>(),
            [Comp::Rclone, Comp::WinFsp]
        );
        assert!(update.notice.contains("Installers finished: rclone"));
        assert!(update.notice.contains("rclone fixture diagnostics"));
        assert!(update.notice.contains(if panic {
            "installer panic"
        } else {
            "installer failure"
        }));
        assert_eq!(update.notice.contains("unconfirmed"), panic);
        assert!(!state.available.contains_key(&Comp::Rclone));
        assert!(state.available.contains_key(&Comp::WinFsp));
        assert!(state.available.contains_key(&Comp::Git));
        assert!(!state.checked.contains(&Comp::WinFsp));
        assert!(
            management
                .poll_using(&mut state, false, &wake, |_, _, _| panic!(
                    "Automatic retry"
                ))
                .is_none()
        );
    }
}

#[test]
fn update_everything_detects_before_checking_when_components_have_never_been_opened() {
    let mut state = State::default();
    let mut management = Management::default();
    management.enqueue(Request::new(Kind::UpdateAll, &state));
    let backend = Fake {
        info: installed(&[Comp::Git]).info,
        check: Some(updates::UpdateCheck {
            available: HashMap::from([(Comp::Git, "2.0".into())]),
            checked: [Comp::Git].into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let detections = backend.detections.clone();
    let calls = backend.calls.clone();
    let wake = Wake::new(|_| {});
    start(&mut management, &mut state, &wake, backend);
    let update = finish(&mut management, &mut state, &wake);
    assert!(!update.failed && state.detected);
    assert_eq!(detections.load(Ordering::Acquire), 1);
    assert_eq!(calls.lock().unwrap()[0].0, Comp::Git);
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert!(!state.available.contains_key(&Comp::Git));
}

#[test]
fn check_failures_remain_explicit_even_if_the_worker_panics_after_publishing_them() {
    for panic in [false, true] {
        let mut state = installed(&[Comp::Git]);
        state.checked_updates = false;
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::UpdateAll, &state));
        let mut backend = Fake {
            check: Some(updates::UpdateCheck {
                errors: vec!["upstream source unavailable".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let calls = backend.calls.clone();
        let wake = Wake::new(|_| {});
        management.poll_using(&mut state, false, &wake, |request, receipts, wake| {
            tasks::spawn("component-test", wake, CancelToken::default(), move || {
                request.perform(
                    |receipt| {
                        let check = matches!(&receipt, Receipt::Checked(_));
                        receipts.send(receipt).unwrap();
                        assert!(!panic || !check, "failure after check receipt");
                        Ok(())
                    },
                    &mut backend,
                )
            })
        });
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert!(update.notice.contains("upstream source unavailable"));
        if panic {
            assert!(update.notice.contains("failure after check receipt"));
        }
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(state.available[&Comp::Git], "2.0");
        assert!(!state.checked_updates);
    }
}

#[test]
fn a_confirmed_registry_receipt_survives_a_lost_terminal_result_and_false_is_not_success() {
    for setting in [true, false] {
        let mut state = State::default();
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::LongPaths, &state));
        let mut backend = Fake {
            setting: Some(Ok(setting)),
            ..Default::default()
        };
        let wake = Wake::new(|_| {});
        management.poll_using(&mut state, false, &wake, |request, receipts, wake| {
            tasks::spawn("component-test", wake, CancelToken::default(), move || {
                request.perform(
                    |receipt| {
                        receipts.send(receipt).unwrap();
                        assert!(!setting, "failure after confirmed setting");
                        Ok(())
                    },
                    &mut backend,
                )
            })
        });
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert_eq!(state.long_paths, Some(Ok(setting)));
        assert!(!update.notice.contains("unconfirmed"));
        if setting {
            assert!(update.notice.contains("long-path support is on"));
            assert!(update.notice.contains("failure after confirmed setting"));
        } else {
            assert!(update.notice.contains("didn't save"));
            assert!(!update.notice.contains("support is on"));
        }
    }
}

#[test]
fn missing_installer_acknowledgments_cannot_be_empty_or_reported_success() {
    for expected in [Vec::new(), vec![Comp::Git]] {
        let mut state = installed(&[Comp::Git]);
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::Install(Comp::Git), &state));
        let wake = Wake::new(|_| {});
        management.poll_using(&mut state, false, &wake, |_, _, wake| {
            tasks::spawn("component-test", wake, CancelToken::default(), move || {
                Ok(expected)
            })
        });
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert!(update.notice.contains("unconfirmed") && update.notice.contains("not replayed"));
        assert!(!update.notice.contains("Installers finished"));
        assert!(!state.checked_updates && !state.checked.contains(&Comp::Git));
        assert_eq!(state.available[&Comp::Git], "2.0");
    }
}

#[test]
fn missing_requirements_use_fresh_presence_without_upgrading_already_installed_tools() {
    let mut state = installed(&Comp::CLOUD);
    let mut management = Management::default();
    management.enqueue(Request::new(Kind::InstallMissing(&Comp::CLOUD), &state));
    let mut info = installed(&[Comp::Rclone, Comp::Git]).info;
    info.insert(Comp::WinFsp, Info::default());
    let backend = Fake {
        info,
        ..Default::default()
    };
    let calls = backend.calls.clone();
    let detections = backend.detections.clone();
    let wake = Wake::new(|_| {});
    start(&mut management, &mut state, &wake, backend);
    let update = finish(&mut management, &mut state, &wake);
    assert!(!update.failed);
    assert_eq!(detections.load(Ordering::Acquire), 1);
    assert_eq!(*calls.lock().unwrap(), [(Comp::WinFsp, Info::default())]);
    assert!(update.notice.contains("Installers finished: WinFsp"));
    assert!(!update.notice.contains("Installers finished: rclone"));
}

#[test]
fn present_requirements_return_an_explicit_no_installer_outcome() {
    let mut state = State::default();
    let mut management = Management::default();
    management.enqueue(Request::new(Kind::InstallMissing(&Comp::CLOUD), &state));
    let backend = Fake {
        info: installed(&Comp::CLOUD).info,
        ..Default::default()
    };
    let calls = backend.calls.clone();
    let wake = Wake::new(|_| {});
    start(&mut management, &mut state, &wake, backend);
    let update = finish(&mut management, &mut state, &wake);
    assert!(!update.failed);
    assert!(calls.lock().unwrap().is_empty());
    assert!(update.notice.contains("already present"));
    assert!(update.notice.contains("No installer was started"));
}

#[test]
fn missing_or_failed_requirement_inspection_stops_the_whole_batch_before_installation() {
    for failed in [false, true] {
        let mut state = State::default();
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::InstallMissing(&Comp::CLOUD), &state));
        let mut info = HashMap::from([(Comp::Rclone, Info::default())]);
        if failed {
            info.insert(
                Comp::WinFsp,
                Info {
                    error: Some("injected component presence error".into()),
                    ..Default::default()
                },
            );
        }
        let backend = Fake {
            info,
            ..Default::default()
        };
        let calls = backend.calls.clone();
        let wake = Wake::new(|_| {});
        start(&mut management, &mut state, &wake, backend);
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert!(calls.lock().unwrap().is_empty());
        assert!(update.notice.contains("No installer was started"));
        assert!(!update.notice.contains("Installers finished"));
        if failed {
            assert!(update.notice.contains("injected component presence error"));
        } else {
            assert!(update.notice.contains("was not checked"));
        }
    }
}

#[test]
fn missing_requirement_batches_retain_confirmed_prefixes_through_later_failures() {
    for panic in [false, true] {
        let mut state = State::default();
        let mut management = Management::default();
        management.enqueue(Request::new(Kind::InstallMissing(&Comp::CLOUD), &state));
        let backend = Fake {
            info: Comp::CLOUD
                .into_iter()
                .map(|comp| (comp, Info::default()))
                .collect(),
            fail: (!panic).then_some(Comp::WinFsp),
            panic: panic.then_some(Comp::WinFsp),
            ..Default::default()
        };
        let calls = backend.calls.clone();
        let wake = Wake::new(|_| {});
        start(&mut management, &mut state, &wake, backend);
        let update = finish(&mut management, &mut state, &wake);
        assert!(update.failed);
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .map(|(comp, _)| *comp)
                .collect::<Vec<_>>(),
            Comp::CLOUD
        );
        assert!(update.notice.contains("Installers finished: rclone"));
        assert!(update.notice.contains("rclone fixture diagnostics"));
        assert!(update.notice.contains(if panic {
            "installer panic"
        } else {
            "installer failure"
        }));
        assert_eq!(update.notice.contains("unconfirmed"), panic);
        assert!(
            management
                .poll_using(&mut state, false, &wake, |_, _, _| panic!(
                    "A partial installer was replayed"
                ))
                .is_none()
        );
    }
}
