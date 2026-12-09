use super::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn returned_dispatch_stays_busy_while_native_thread_lifetime_is_retained() {
    let mut host = ShellHost::empty(&Wake::new(|_| {}));
    let (release, release_rx) = mpsc::channel();
    host.start_worker(move |rx, out, _, _, _| {
        let Work::Request(id, _) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("Missing native request");
        };
        assert!(out.send(Event::Started(id)).is_ok());
        assert!(out.send(Event::Returned(id, Ok(()))).is_ok());
        assert!(matches!(rx.recv_timeout(TIMEOUT).unwrap(), Work::Stop));
        assert!(
            out.send(Event::Waiting(Ok(native::Waiting {
                references: 1,
                windows: 1,
            })))
            .is_ok()
        );
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(())
    })
    .unwrap();
    host.send(request(r"C:\owned\retained")).unwrap();
    host.shutdown().unwrap();
    let update = wait_for(&mut host, |host| host.waiting().is_some());
    assert!(!update.failed && update.notices.is_empty());
    assert!(host.pending.is_empty() && host.is_busy() && host.is_running());
    assert!(host.send(request(r"C:\owned\blocked")).is_err());
    release.send(()).unwrap();
    let update = wait_for(&mut host, |host| !host.is_running());
    assert!(!update.failed && update.notices.is_empty() && !host.is_busy());
}

fn request(path: &str) -> Request {
    Request::Verb {
        target: Target::Items(vec![PathBuf::from(path)]),
        verb: "properties",
    }
}

fn wait_for(host: &mut ShellHost, done: impl Fn(&ShellHost) -> bool) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    let mut update = Update::default();
    loop {
        let next = host.poll();
        update.notices.extend(next.notices);
        update.replies.extend(next.replies);
        update.failed |= next.failed;
        if done(host) {
            return update;
        }
        assert!(
            Instant::now() < deadline,
            "Native shell task did not settle"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn closing_retains_native_intent_and_keep_running_waits_for_actual_exit() {
    let owner = thread::current().id();
    let held = AtomicBool::new(false);
    let (queued_tx, queued_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::channel();
    let exit_rx = Mutex::new(exit_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && !held.swap(true, Ordering::Relaxed) {
            queued_tx.send(()).unwrap();
            exit_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let (captured_tx, captured_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut host = ShellHost::empty(&wake);
    host.start_worker(move |rx, out, _, _, _| {
        let Work::Request(id, Request::Verb { target, verb }) = rx.recv_timeout(TIMEOUT).unwrap()
        else {
            panic!("Native request changed");
        };
        assert_eq!(verb, "properties");
        captured_tx.send(target).unwrap();
        assert!(out.send(Event::Started(id)).is_ok());
        release_rx.recv_timeout(TIMEOUT).unwrap();
        assert!(out.send(Event::Returned(id, Ok(()))).is_ok());
        assert!(matches!(rx.recv_timeout(TIMEOUT).unwrap(), Work::Stop));
        Ok(())
    })
    .unwrap();
    let generation = host.worker.as_ref().unwrap().task.generation();
    let units: Vec<_> = r"C:\owned\"
        .encode_utf16()
        .chain([0xd800, 32, 46])
        .collect();
    let native_path = PathBuf::from(OsString::from_wide(&units));
    let mut paths = vec![native_path.clone()];
    host.send(Request::Verb {
        target: Target::Items(paths.clone()),
        verb: "properties",
    })
    .unwrap();
    paths.clear();
    assert_eq!(
        captured_rx.recv_timeout(TIMEOUT).unwrap(),
        Target::Items(vec![native_path])
    );
    host.shutdown().unwrap();
    assert!(host.is_busy() && host.is_running());
    assert!(
        host.send(request(r"C:\owned\blocked"))
            .unwrap_err()
            .contains("Keep running")
    );
    release_tx.send(()).unwrap();
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(!host.poll().failed);
    assert!(!host.is_busy() && host.is_running());
    host.keep_running();
    assert!(
        host.send(request(r"C:\owned\not-yet"))
            .unwrap_err()
            .contains("still stopping")
    );
    exit_tx.send(()).unwrap();
    let restarted = wait_for(&mut host, |host| {
        host.worker
            .as_ref()
            .is_some_and(|worker| worker.task.generation() != generation)
    });
    assert!(!restarted.failed && restarted.notices.is_empty());
    host.shutdown().unwrap();
    let stopped = wait_for(&mut host, |host| !host.is_running());
    assert!(!stopped.failed && stopped.notices.is_empty());
}

#[test]
fn original_and_late_errors_preserve_replies_and_separate_unknown_from_unstarted() {
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            panic!("native shell late wake failure");
        }
    });
    let mut host = ShellHost::empty(&wake);
    let (release_tx, release_rx) = mpsc::channel();
    host.start_worker(move |rx, out, _, _, _| {
        release_rx.recv_timeout(TIMEOUT).unwrap();
        let Work::Request(first, _) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("Missing first request");
        };
        assert!(out.send(Event::Started(first)).is_ok());
        assert!(
            out.send(Event::Reply(Reply::Run {
                command: lucis_rover_platform::shell_menu::Action::Refresh,
                target: Target::Background(PathBuf::from(r"C:\owned\one")),
                origin: Some(PathBuf::from(r"C:\owned\one")),
            }))
            .is_ok()
        );
        assert!(out.send(Event::Returned(first, Ok(()))).is_ok());
        let Work::Request(second, _) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("Missing second request");
        };
        assert!(out.send(Event::Started(second)).is_ok());
        Err("original native dispatch failure".into())
    })
    .unwrap();
    for path in [r"C:\owned\one", r"C:\owned\two", r"C:\owned\three"] {
        host.send(request(path)).unwrap();
    }
    release_tx.send(()).unwrap();
    let update = wait_for(&mut host, |host| !host.is_running());
    let errors = update.notices.join("\n");
    assert!(update.failed);
    assert!(errors.contains("original native dispatch failure"));
    assert!(errors.contains("native shell late wake failure"));
    assert!(errors.contains(r"properties for C:\owned\two stopped without a confirmed outcome"));
    assert!(errors.contains(r"properties for C:\owned\three was not started"));
    assert!(!errors.contains(r"properties for C:\owned\one stopped"));
    assert!(matches!(
        update.replies.as_slice(),
        [Reply::Run {
            command: lucis_rover_platform::shell_menu::Action::Refresh,
            ..
        }]
    ));
    let next = host.poll();
    assert!(next.notices.is_empty() && next.replies.is_empty() && !host.is_busy());
}

#[test]
fn startup_failure_keeps_unstarted_requests_explicit_and_never_automatically_retries_them() {
    let mut host = ShellHost::empty(&Wake::new(|_| {}));
    let calls = Arc::new(AtomicUsize::new(0));
    let worker_calls = calls.clone();
    let (release_tx, release_rx) = mpsc::channel();
    host.start_worker(move |rx, _, _, _, _| {
        worker_calls.fetch_add(1, Ordering::Relaxed);
        release_rx.recv_timeout(TIMEOUT).unwrap();
        drop(rx);
        Err("native apartment unavailable".into())
    })
    .unwrap();
    host.send(request(r"C:\owned\original")).unwrap();
    host.shutdown().unwrap();
    release_tx.send(()).unwrap();
    let failed = wait_for(&mut host, |host| !host.is_running());
    let errors = failed.notices.join("\n");
    assert!(failed.failed && errors.contains("native apartment unavailable"));
    assert!(errors.contains(r"properties for C:\owned\original was not started"));
    assert!(!host.is_busy() && host.poll().notices.is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    host.keep_running();
    let (seen_tx, seen_rx) = mpsc::channel();
    host.start_worker(move |rx, out, _, _, _| {
        let Work::Request(id, _) = rx.recv_timeout(TIMEOUT).unwrap() else {
            panic!("Missing explicit new request");
        };
        seen_tx.send(id).unwrap();
        assert!(out.send(Event::Started(id)).is_ok());
        assert!(out.send(Event::Returned(id, Ok(()))).is_ok());
        assert!(matches!(rx.recv_timeout(TIMEOUT).unwrap(), Work::Stop));
        Ok(())
    })
    .unwrap();
    host.send(request(r"C:\owned\new-request")).unwrap();
    assert_eq!(seen_rx.recv_timeout(TIMEOUT).unwrap(), 2);
    host.shutdown().unwrap();
    let recovered = wait_for(&mut host, |host| !host.is_running());
    assert!(!recovered.failed && recovered.notices.is_empty());
}

#[test]
fn real_private_native_host_finishes_accepted_probes_and_restarts_without_running_shell_verbs() {
    let mut host = ShellHost::start(&Wake::new(|_| {}));
    let effects = Arc::new(AtomicUsize::new(0));
    let worker_effects = effects.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    host.send(Request::Probe(Box::new(move || {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        worker_effects.fetch_add(1, Ordering::Relaxed);
        Err("injected native request failure".into())
    })))
    .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let worker_effects = effects.clone();
    host.send(Request::Probe(Box::new(move || {
        worker_effects.fetch_add(10, Ordering::Relaxed);
        Ok(())
    })))
    .unwrap();
    host.shutdown().unwrap();
    assert!(host.is_busy() && host.is_running());
    release_tx.send(()).unwrap();
    let stopped = wait_for(&mut host, |host| !host.is_running());
    assert!(
        stopped.failed
            && stopped
                .notices
                .join("\n")
                .contains("injected native request failure")
    );
    assert_eq!(effects.load(Ordering::Relaxed), 11);
    host.keep_running();
    let worker_effects = effects.clone();
    host.send(Request::Probe(Box::new(move || {
        worker_effects.fetch_add(100, Ordering::Relaxed);
        Ok(())
    })))
    .unwrap();
    host.shutdown().unwrap();
    let restarted = wait_for(&mut host, |host| !host.is_running());
    assert!(!restarted.failed && restarted.notices.is_empty());
    assert_eq!(effects.load(Ordering::Relaxed), 111);
}
