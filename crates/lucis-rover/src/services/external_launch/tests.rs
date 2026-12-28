use super::*;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn finish(launches: &mut Launches) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    let mut update = Update::default();
    loop {
        let next = launches.poll();
        update.notices.extend(next.notices);
        update.failed |= next.failed;
        if !launches.is_busy() {
            return update;
        }
        assert!(Instant::now() < deadline, "Launch tasks did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn file(name: &str) -> Request {
    Request::File(PathBuf::from(r"C:\owned").join(name))
}

#[test]
fn mixed_results_preserve_native_intent_and_late_exit_failure() {
    let units: Vec<_> = r"C:\owned\"
        .encode_utf16()
        .chain([0xd800, 32, 46])
        .collect();
    let native = PathBuf::from(OsString::from_wide(&units));
    let mut requests = vec![
        Request::File(native.clone()),
        Request::OpenWith(PathBuf::from(r"C:\owned\chooser.txt")),
        Request::Terminal(native.clone()),
        Request::Elevated(Some(native.clone())),
        Request::Explorer(native.clone()),
        Request::Reveal(native),
    ];
    let original = requests.clone();
    let owner = thread::current().id();
    let wakes = AtomicUsize::new(0);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && wakes.fetch_add(1, Ordering::Relaxed) == 6 {
            panic!("launch results retained through late wake failure");
        }
    });
    let (seen_tx, seen_rx) = mpsc::channel();
    let mut launches = Launches::default();
    launches
        .submit_with(requests.clone(), &wake, move |request| {
            seen_tx.send(request.clone()).unwrap();
            match request {
                Request::OpenWith(_) => Err("chooser unavailable".into()),
                Request::Terminal(_) => Err("terminal unavailable".into()),
                _ => Ok(()),
            }
        })
        .unwrap();
    requests.clear();
    let update = finish(&mut launches);
    assert_eq!(seen_rx.try_iter().collect::<Vec<_>>(), original);
    let errors = update.notices.join("\n");
    assert!(update.failed);
    assert!(errors.contains("chooser unavailable") && errors.contains("terminal unavailable"));
    assert!(errors.contains("6 of 6") && errors.contains("late wake failure"));
    assert!(!errors.contains("no confirmed outcome") && !errors.contains("were not started"));
    assert!(launches.poll().notices.is_empty());
}

#[test]
fn a_mid_batch_panic_distinguishes_returned_unconfirmed_and_unstarted_requests() {
    let mut launches = Launches::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let worker_calls = calls.clone();
    launches
        .submit_with(
            vec![file("a.txt"), file("b.txt"), file("c.txt")],
            &Wake::new(|_| {}),
            move |_| {
                if worker_calls.fetch_add(1, Ordering::Relaxed) == 1 {
                    panic!("lost result after dispatch");
                }
                Ok(())
            },
        )
        .unwrap();
    let update = finish(&mut launches);
    let errors = update.notices.join("\n");
    assert!(update.failed && errors.contains("lost result after dispatch"));
    assert!(errors.contains("1 of 3"));
    assert!(
        errors.contains("open \"b.txt\" has no confirmed outcome")
            && errors.contains("Check before retrying")
    );
    assert!(errors.contains("1 accepted launch request(s) were not started"));
    assert!(!errors.contains("open \"a.txt\" has no confirmed outcome"));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert!(!launches.is_busy() && launches.poll().notices.is_empty());
}

#[test]
fn closing_and_keep_running_preserve_accepted_work_until_actual_thread_exit() {
    let owner = thread::current().id();
    let wakes = AtomicUsize::new(0);
    let (queued_tx, queued_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::channel();
    let exit_rx = Mutex::new(exit_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && wakes.fetch_add(1, Ordering::Relaxed) == 1 {
            queued_tx.send(()).unwrap();
            exit_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let request = Request::Terminal(PathBuf::from(r"C:\owned\original"));
    let mut launches = Launches::default();
    launches
        .submit_with(vec![request.clone()], &wake, move |request| {
            started_tx.send(request.clone()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(started_rx.recv_timeout(TIMEOUT).unwrap(), request);
    launches.block_new();
    assert!(
        launches
            .submit_with(vec![file("blocked.txt")], &Wake::new(|_| {}), |_| {
                panic!("Closing accepted a new launch")
            })
            .unwrap_err()
            .contains("Keep running")
    );
    assert!(launches.is_busy() && launches.poll().notices.is_empty());
    launches.keep_running();
    let (next_tx, next_rx) = mpsc::channel();
    launches
        .submit_with(
            vec![file("another.txt")],
            &Wake::new(|_| {}),
            move |request| {
                next_tx.send(request.clone()).unwrap();
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(next_rx.recv_timeout(TIMEOUT).unwrap(), file("another.txt"));
    release_tx.send(()).unwrap();
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(launches.poll().notices.is_empty() && launches.is_busy());
    exit_tx.send(()).unwrap();
    let update = finish(&mut launches);
    assert!(!update.failed && update.notices.is_empty());
}

#[test]
fn an_early_domain_error_remains_failed_after_later_pending_work_finishes() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut first = true;
    let mut launches = Launches::default();
    launches
        .submit_with(
            vec![file("missing.txt"), file("held.txt")],
            &Wake::new(|_| {}),
            move |_| {
                if first {
                    first = false;
                    Err("native opener unavailable".into())
                } else {
                    started_tx.send(()).unwrap();
                    release_rx.recv_timeout(TIMEOUT).unwrap();
                    Ok(())
                }
            },
        )
        .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    let early = launches.poll();
    assert!(launches.is_busy() && !early.failed);
    assert_eq!(early.notices.len(), 1);
    assert!(early.notices[0].contains("native opener unavailable"));
    launches.block_new();
    release_tx.send(()).unwrap();
    let done = finish(&mut launches);
    assert!(done.failed && done.notices.is_empty());
}

#[test]
fn dropping_the_owner_retains_started_work_but_cancels_unstarted_launches() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let worker_calls = calls.clone();
    let mut launches = Launches::default();
    launches
        .submit_with(
            vec![file("started.txt"), file("unstarted.txt")],
            &Wake::new(move |_| {
                done_tx.send(()).unwrap();
            }),
            move |_| {
                worker_calls.fetch_add(1, Ordering::Relaxed);
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(TIMEOUT).unwrap();
                Ok(())
            },
        )
        .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    drop(launches);
    release_tx.send(()).unwrap();
    done_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn network_launches_freeze_targets_and_report_success_only_after_dispatch() {
    let mut requests = vec![
        Request::Explorer(PathBuf::from("ftp://owned/original")),
        Request::SharingSettings,
    ];
    let original = requests.clone();
    let owner = thread::current().id();
    let wakes = AtomicUsize::new(0);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && wakes.fetch_add(1, Ordering::Relaxed) == 2 {
            panic!("late network launch wake failure");
        }
    });
    let (seen_tx, seen_rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut launches = Launches::default();
    launches
        .submit_with(requests.clone(), &wake, move |request| {
            seen_tx.send(request.clone()).unwrap();
            match request {
                Request::Explorer(_) => {
                    started_tx.send(()).unwrap();
                    release_rx.recv_timeout(TIMEOUT).unwrap();
                    Ok(())
                }
                Request::SharingSettings => Err("injected sharing settings failure".into()),
                _ => panic!("Unexpected network launch"),
            }
        })
        .unwrap();
    requests.clear();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(launches.is_busy() && launches.poll().notices.is_empty());
    release_tx.send(()).unwrap();
    let update = finish(&mut launches);
    assert_eq!(seen_rx.try_iter().collect::<Vec<_>>(), original);
    let notices = update.notices.join("\n");
    assert!(update.failed && notices.contains("FTP sites open in Windows Explorer."));
    assert!(notices.contains("injected sharing settings failure"));
    assert!(notices.contains("late network launch wake failure"));
    assert!(!notices.contains("no confirmed outcome"));
}
