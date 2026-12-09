use super::*;
use std::{
    sync::{Mutex, atomic::AtomicUsize},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const TEST_WAIT: Duration = Duration::from_secs(10);

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn enqueue(queries: &Queries, root: &str, wake: &Wake) -> (Receiver<Answer>, Arc<AtomicBool>) {
    let (reply, answer) = mpsc::sync_channel(1);
    let live = Arc::new(AtomicBool::new(true));
    queries
        .requests
        .try_send(Request {
            root: PathBuf::from(root),
            reply,
            live: live.clone(),
            wake: wake.clone(),
        })
        .unwrap_or_else(|_| panic!("Owned scope fixture couldn't submit its request"));
    (answer, live)
}

struct Release(SyncSender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn held_wake(failure: bool) -> (Wake, Receiver<()>, Release) {
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let wake = Wake::new(move |delay| {
        if delay.is_zero()
            && thread::current()
                .name()
                .is_some_and(|name| name.starts_with("lucis-windows-search-scope-"))
        {
            ready.send(()).unwrap();
            released.lock().unwrap().recv_timeout(TEST_WAIT).unwrap();
            assert!(!failure, "late owned scope wake failure");
        }
    });
    (wake, waiting, Release(release))
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + TEST_WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "Owned scope fixture timed out");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn scope_answer_waits_for_actual_exit_and_busy_requests_cannot_overlap() {
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let mut queries = Queries::with_read(Arc::new(move |_, _| {
        called.fetch_add(1, Ordering::AcqRel);
        Ok(Coverage::NotIndexed)
    }));
    let (held, waiting, release) = held_wake(false);
    let (first, _) = enqueue(&queries, r"C:\owned\first", &held);
    assert!(queries.poll().is_empty());
    waiting.recv_timeout(TEST_WAIT).unwrap();
    assert!(queries.poll().is_empty());
    assert!(matches!(first.try_recv(), Err(mpsc::TryRecvError::Empty)));
    let (second, _) = enqueue(&queries, r"C:\owned\second", &wake());
    assert!(queries.poll().is_empty());
    assert_eq!(second.try_recv().unwrap(), Err(Error::Busy));
    assert_eq!(calls.load(Ordering::Acquire), 1);
    drop(release);
    until(|| {
        assert!(queries.poll().is_empty());
        queries.running.is_none()
    });
    assert_eq!(first.try_recv().unwrap(), Ok(Coverage::NotIndexed));
    let (fresh, _) = enqueue(&queries, r"C:\owned\second", &wake());
    queries.poll();
    until(|| {
        assert!(queries.poll().is_empty());
        queries.running.is_none()
    });
    assert_eq!(fresh.try_recv().unwrap(), Ok(Coverage::NotIndexed));
    assert_eq!(calls.load(Ordering::Acquire), 2);
}

#[test]
fn cancellation_keeps_the_native_slot_and_never_revives_queued_success() {
    let mut queries = Queries::with_read(Arc::new(|_, _| Ok(Coverage::Indexed)));
    let (held, waiting, release) = held_wake(false);
    let (first, _) = enqueue(&queries, r"C:\owned\first", &held);
    queries.poll();
    waiting.recv_timeout(TEST_WAIT).unwrap();
    queries.cancel();
    assert_eq!(first.try_recv().unwrap(), Err(Error::Cancelled));
    assert!(queries.running.is_some());
    let (second, _) = enqueue(&queries, r"C:\owned\second", &wake());
    assert!(queries.poll().is_empty());
    assert_eq!(second.try_recv().unwrap(), Err(Error::Busy));
    drop(release);
    until(|| {
        assert!(queries.poll().is_empty());
        queries.running.is_none()
    });
    assert!(matches!(
        first.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
fn timed_out_client_falls_back_while_its_uncancellable_native_read_stays_owned() {
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::sync_channel(1);
    let release = Release(release);
    let released = Mutex::new(released);
    let mut queries = Queries::with_read(Arc::new(move |_, _| {
        called.fetch_add(1, Ordering::AcqRel);
        ready.send(()).unwrap();
        released.lock().unwrap().recv_timeout(TEST_WAIT).unwrap();
        Ok(Coverage::Indexed)
    }));
    let client = queries.client(&wake());
    let mut caller = tasks::spawn(
        "owned-scope-client",
        &wake(),
        CancelToken::default(),
        move || {
            client.check_until(
                Path::new(r"C:\owned\first"),
                &AtomicBool::new(false),
                Duration::from_millis(100),
            )
        },
    )
    .unwrap();
    until(|| {
        assert!(queries.poll().is_empty());
        queries.running.is_some()
    });
    waiting.recv_timeout(TEST_WAIT).unwrap();
    let mut result = None;
    until(|| {
        assert!(queries.poll().is_empty());
        result = caller.try_take();
        result.is_some()
    });
    assert_eq!(result.unwrap().unwrap(), Err(Error::TimedOut));
    assert!(queries.running.is_some());
    let (second, _) = enqueue(&queries, r"C:\owned\second", &wake());
    assert!(queries.poll().is_empty());
    assert_eq!(second.try_recv().unwrap(), Err(Error::Busy));
    assert_eq!(calls.load(Ordering::Acquire), 1);
    drop(release);
    until(|| {
        assert!(queries.poll().is_empty());
        queries.running.is_none()
    });
}

#[test]
fn cancelled_or_expired_queued_requests_never_start_native_inspection() {
    let calls = Arc::new(AtomicUsize::new(0));
    let called = calls.clone();
    let mut queries = Queries::with_read(Arc::new(move |_, _| {
        called.fetch_add(1, Ordering::AcqRel);
        Ok(Coverage::Indexed)
    }));
    let (queued, _) = enqueue(&queries, r"C:\owned\first", &wake());
    queries.cancel();
    assert_eq!(queued.try_recv().unwrap(), Err(Error::Cancelled));
    assert!(queries.poll().is_empty() && queries.running.is_none());
    let client = queries.client(&wake());
    assert_eq!(
        client.check_until(
            Path::new(r"C:\owned\expired"),
            &AtomicBool::new(false),
            Duration::ZERO
        ),
        Err(Error::TimedOut)
    );
    assert!(queries.poll().is_empty() && queries.running.is_none());
    assert_eq!(
        client.check(Path::new(r"C:\owned\cancelled"), &AtomicBool::new(true)),
        Err(Error::Cancelled)
    );
    assert!(queries.poll().is_empty() && queries.running.is_none());
    assert_eq!(calls.load(Ordering::Acquire), 0);
    drop(queries);
    assert_eq!(
        client.check(Path::new(r"C:\owned\closed"), &AtomicBool::new(false)),
        Err(Error::Closed)
    );
}

#[test]
fn retired_native_and_late_exit_failures_remain_explicit() {
    let mut queries = Queries::with_read(Arc::new(|_, _| Err("owned native scope failure".into())));
    let (held, waiting, release) = held_wake(true);
    let (_, live) = enqueue(&queries, r"C:\owned\first", &held);
    queries.poll();
    waiting.recv_timeout(TEST_WAIT).unwrap();
    live.store(false, Ordering::Release);
    assert!(queries.poll().is_empty());
    drop(release);
    let mut notices = Vec::new();
    until(|| {
        notices.extend(queries.poll());
        queries.running.is_none()
    });
    let notice = notices.join("\n");
    assert!(notice.contains("owned native scope failure"), "{notice}");
    assert!(notice.contains("late owned scope wake failure"), "{notice}");
}

#[test]
fn failed_scope_check_preserves_owned_walk_results_and_its_diagnostic() {
    use crate::search::{Engines, SearchOptions, SearchRequest};
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("lucis-scope-walk-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            std::fs::remove_file(self.0.join("inside.txt")).unwrap();
            std::fs::remove_dir(&self.0).unwrap();
        }
    }
    let _cleanup = Cleanup(root.clone());
    let file = root.join("inside.txt");
    std::fs::write(&file, b"owned readable search fixture").unwrap();
    let request = SearchRequest::new(SearchOptions {
        root,
        name_pattern: "inside".into(),
        ..SearchOptions::default()
    })
    .unwrap();
    let mut queries =
        Queries::with_read(Arc::new(|_, _| Err("owned scope inspection failed".into())));
    let engines = Engines {
        windows_search: true,
        scopes: Some(queries.client(&wake())),
        ..Engines::default()
    };
    let cancel = CancelToken::default();
    let worker_cancel = cancel.clone();
    let mut caller = tasks::spawn("owned-scope-search", &wake(), cancel, move || {
        crate::search::run_best(request, engines, worker_cancel.flag())
    })
    .unwrap();
    let mut report = None;
    let mut notices = Vec::new();
    until(|| {
        notices.extend(queries.poll());
        report = caller.try_take();
        report.is_some()
    });
    let report = report.unwrap().unwrap();
    assert!(!report.indexed && !report.cancelled);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, file);
    assert!(
        report
            .note
            .unwrap()
            .contains("owned scope inspection failed")
    );
    assert!(notices.join("\n").contains("owned scope inspection failed"));
    assert_eq!(
        std::fs::read(file).unwrap(),
        b"owned readable search fixture"
    );
}
