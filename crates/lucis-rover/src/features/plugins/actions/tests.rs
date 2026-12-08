use super::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn intent() -> Intent {
    let action = mp::Manifest::parse(
        r#"
id = "owned-plugin"
name = "Owned plugin"
[[action]]
id = "owned-action"
title = "Owned action"
powershell = "owned.ps1"
args = ["{paths}", "{dir}", "{plugin}"]
output = "clipboard"
refresh = true
"#,
    )
    .unwrap()
    .actions
    .remove(0);
    Intent {
        action,
        plugin_dir: r"C:\owned\plugin".into(),
        items: vec![mp::Item {
            path: r"C:\owned\selected".into(),
            is_dir: false,
        }],
        dir: r"C:\owned\folder".into(),
    }
}

fn start(
    state: &mut PluginState,
    intent: Intent,
    wake: &Wake,
    work: impl FnOnce(Intent) -> Result<String, String> + Send + 'static,
) {
    state
        .start_action_using(intent, |intent| {
            let intent = intent.clone();
            tasks::spawn("plugin-action", wake, CancelToken::default(), move || {
                work(intent)
            })
        })
        .unwrap();
}

fn finish(state: &mut PluginState) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(update) = state.poll_actions() {
            assert!(!state.actions_running());
            return update;
        }
        assert!(Instant::now() < deadline, "Plugin action did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn command_arguments(intent: &Intent) -> Vec<OsString> {
    let runs = mp::plan(
        &intent.action,
        &intent.items,
        &intent.dir,
        &intent.plugin_dir,
    );
    assert_eq!(runs.len(), 1);
    let command = runs[0].command();
    assert_eq!(command.get_current_dir(), Some(intent.dir.as_path()));
    command.get_args().map(OsString::from).collect()
}

fn held_wake(fail: bool) -> (Wake, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let owner = thread::current().id();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(!fail, "late plugin action wake failure");
        }
    });
    (wake, ready_rx, release_tx)
}

#[test]
fn accepted_actions_freeze_native_arguments_and_survive_changed_plugin_drafts() {
    let units: Vec<_> = "selected-{dir}-"
        .encode_utf16()
        .chain([0xd800, 32, 46])
        .collect();
    let mut draft = intent();
    draft.items[0].path = draft.dir.join(OsString::from_wide(&units));
    draft.items[0].is_dir = true;
    let accepted = draft.clone();
    let expected = command_arguments(&accepted);
    let mut state = PluginState::default();
    let (seen_tx, seen_rx) = mpsc::channel();
    let (wake, ready, release) = held_wake(false);
    start(&mut state, draft.clone(), &wake, move |intent| {
        let args = command_arguments(&intent);
        seen_tx.send((intent, args)).unwrap();
        Ok("accepted output\n".into())
    });
    ready.recv_timeout(TIMEOUT).unwrap();
    draft.action.title = "Later title".into();
    draft.action.args = Some(Vec::new());
    draft.action.output = mp::Output::None;
    draft.action.window = true;
    draft.action.refresh = false;
    draft.plugin_dir = r"C:\other\plugin".into();
    draft.dir = r"C:\other\folder".into();
    draft.items[0].path = draft.dir.join("other");
    state.confirm = Some(super::super::state::Confirm {
        text: "Later confirmation".into(),
        action: draft.action,
        plugin_dir: draft.plugin_dir,
        items: draft.items,
        dir: draft.dir,
    });
    state.columns.clear();
    let (seen, args) = seen_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(args, expected);
    assert!(
        args.iter()
            .any(|arg| arg == accepted.items[0].path.as_os_str())
    );
    assert_eq!(seen.items[0].path, accepted.items[0].path);
    assert!(seen.items[0].is_dir && seen.action.refresh && !seen.action.window);
    assert_eq!(seen.dir, accepted.dir);
    assert_eq!(seen.plugin_dir, accepted.plugin_dir);
    assert_eq!(state.action_label(), Some("Owned action"));
    assert!(state.poll_actions().is_none());
    release.send(()).unwrap();
    let update = finish(&mut state);
    let output = update
        .intent
        .output(update.result.unwrap().unwrap().as_str());
    assert_eq!(output.clipboard.as_deref(), Some("accepted output"));
    assert!(!update.failed && update.intent.action.refresh);
}

#[test]
fn closing_and_keep_running_retain_the_live_action_without_cancelling_or_replacing_it() {
    let mut state = PluginState::default();
    let (wake, ready, release) = held_wake(false);
    let cancel = CancelToken::default();
    state
        .start_action_using(intent(), |_| {
            tasks::spawn("plugin-action", &wake, cancel.clone(), || Ok(String::new()))
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    state.block_actions();
    assert!(
        state
            .start_action_using(intent(), |_| panic!("Closing accepted a plugin action"))
            .unwrap_err()
            .contains("Keep running")
    );
    assert!(!cancel.is_cancelled() && state.poll_actions().is_none());
    state.resume_actions();
    assert!(
        state
            .start_action_using(intent(), |_| panic!("Accepted action was replaced"))
            .unwrap_err()
            .contains("current plugin action")
    );
    assert!(state.actions_running() && !cancel.is_cancelled());
    release.send(()).unwrap();
    assert!(!finish(&mut state).failed);
    state.block_actions();
    assert!(
        state
            .start_action_using(intent(), |_| panic!("Late-frame action was accepted"))
            .unwrap_err()
            .contains("Keep running")
    );
    state.resume_actions();
    start(&mut state, intent(), &Wake::new(|_| {}), |_| {
        Ok(String::new())
    });
    assert!(!finish(&mut state).failed);
}

#[test]
fn confirmed_output_and_domain_errors_survive_independent_late_exit_failure() {
    for result in [
        Ok("confirmed output\n".to_owned()),
        Err("second run failed after earlier changes".to_owned()),
    ] {
        let expected = result.clone();
        let mut state = PluginState::default();
        let (wake, ready, release) = held_wake(true);
        start(&mut state, intent(), &wake, move |_| result);
        ready.recv_timeout(TIMEOUT).unwrap();
        assert!(state.poll_actions().is_none());
        release.send(()).unwrap();
        let update = finish(&mut state);
        assert_eq!(update.result.as_ref(), Some(&expected));
        assert!(update.failed);
        let error = state.action_error().unwrap();
        assert!(error.contains("late plugin action wake failure"));
        let mut notices = update.notices.clone();
        match expected {
            Ok(text) => {
                let output = update.intent.output(&text);
                assert_eq!(output.clipboard.as_deref(), Some("confirmed output"));
                notices.extend(output.notice);
                assert!(notices.iter().any(|message| message.starts_with("Copied:")));
                assert!(!error.contains("may already have changed"));
            }
            Err(message) => {
                assert!(error.contains(&message) && error.contains("may already have changed"));
            }
        }
        assert!(
            notices
                .join("\n")
                .contains("late plugin action wake failure")
        );
        assert!(state.poll_actions().is_none());
    }
}

#[test]
fn spawn_failure_accepts_nothing_and_a_manual_retry_clears_the_error() {
    let mut state = PluginState::default();
    let error = state
        .start_action_using(intent(), |_| {
            Err(TaskError::Spawn {
                name: "plugin-action".into(),
                error: std::io::Error::other("injected plugin spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected plugin spawn failure"));
    assert_eq!(state.action_error(), Some(error.as_str()));
    assert!(!state.actions_running() && state.poll_actions().is_none());
    assert!(!error.contains("may already have changed"));
    start(&mut state, intent(), &Wake::new(|_| {}), |_| {
        Ok(String::new())
    });
    assert!(state.action_error().is_none());
    assert!(!finish(&mut state).failed);
}

#[test]
fn a_missing_report_after_partial_effects_is_explicit_and_never_automatically_replayed() {
    let mut state = PluginState::default();
    let (effect_tx, effect_rx) = mpsc::channel();
    let mut request = intent();
    request.action.refresh = false;
    request.items.push(mp::Item {
        path: r"C:\owned\second".into(),
        is_dir: false,
    });
    start(&mut state, request, &Wake::new(|_| {}), move |_| {
        effect_tx.send(()).unwrap();
        panic!("lost plugin action acknowledgment after the first run");
    });
    let update = finish(&mut state);
    assert!(update.result.is_none() && update.failed);
    assert_eq!(update.intent.items.len(), 2);
    assert!(!update.intent.action.refresh);
    let changes = update.changes().unwrap();
    assert!(changes.affects(std::path::Path::new(r"C:\owned\folder")));
    assert!(changes.affects(std::path::Path::new(r"C:\owned\second")));
    assert!(!changes.affects(std::path::Path::new(r"D:\unrelated")));
    let error = state.action_error().unwrap();
    assert!(
        error.contains("lost plugin action acknowledgment")
            && error.contains("may already have changed")
    );
    assert!(error.contains("will not be replayed automatically"));
    assert_eq!(effect_rx.try_iter().count(), 1);
    assert!(state.poll_actions().is_none() && !state.actions_running());
}

#[test]
fn windowed_actions_report_dispatch_without_claiming_completion_or_copying_missing_output() {
    for mode in [mp::Output::Notify, mp::Output::Clipboard] {
        let mut state = PluginState::default();
        let mut request = intent();
        request.action.window = true;
        request.action.output = mode;
        request.action.refresh = false;
        start(&mut state, request, &Wake::new(|_| {}), |_| {
            Ok(String::new())
        });
        let update = finish(&mut state);
        assert!(update.changes().is_none());
        let output = update.intent.output(&update.result.unwrap().unwrap());
        let notice = output.notice.unwrap();
        assert!(notice.contains("started") && notice.contains("independently"));
        assert!(!notice.contains("finished") && !notice.contains("gave no output"));
        assert!(output.clipboard.is_none() && !update.failed);
    }
}
