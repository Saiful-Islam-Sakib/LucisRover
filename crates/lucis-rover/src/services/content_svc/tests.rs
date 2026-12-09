use super::*;
use lucis_rover_content::store::{Stamp, Store};
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc},
    time::SystemTime,
};
use worker::{finish, stamp_of};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Fixture(PathBuf, ContentService);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "lucis-content-service-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("source")).unwrap();
        fs::write(root.join("source").join("inside.txt"), b"needle inside").unwrap();
        Self(root, ContentService::default())
    }

    fn shared(&self) -> Shared {
        let source = self.0.join("source");
        let built = lucis_rover_index::walk::build(
            &[source],
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap();
        Shared::new(
            &Wanted {
                names: index_svc::Shared::fixture(built.index),
                excludes: Vec::new(),
            },
            &Wake::new(|_| {}),
        )
    }

    fn stop(&mut self) -> Vec<String> {
        self.1.shutdown();
        let deadline = Instant::now() + TIMEOUT;
        let mut notices = Vec::new();
        while self.1.is_busy() && Instant::now() < deadline {
            notices.extend(self.1.configure(false, None, &[], &Wake::new(|_| {})));
            thread::sleep(Duration::from_millis(1));
        }
        notices
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for error in self.stop() {
            eprintln!("Owned content-service shutdown: {error}");
        }
        if self.1.is_busy() {
            eprintln!(
                "Retaining active content-service fixture: {}",
                self.0.display()
            );
            return;
        }
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned content-service fixture cleanup failed: {error}");
        }
    }
}

fn poll(
    model: &mut ContentService,
    names: &Arc<index_svc::Shared>,
    excludes: &[String],
) -> Vec<String> {
    model.configure_using(true, Some(names), excludes, &Wake::new(|_| {}), |_, _| {
        panic!("An unchanged or failed content service restarted")
    })
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "Content-service condition did not settle"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn start_real(fixture: &mut Fixture, names: &Arc<index_svc::Shared>, excludes: &[String]) {
    let cache = fixture.0.join("content");
    let notices = fixture.1.configure_using(
        true,
        Some(names),
        excludes,
        &Wake::new(|_| {}),
        move |shared, rebuild| worker::run_at(&shared, &cache, rebuild),
    );
    assert!(notices.is_empty(), "{notices:?}");
    until(|| {
        let notices = poll(&mut fixture.1, names, excludes);
        assert!(notices.is_empty(), "{notices:?}");
        fixture.1.shared().is_some_and(|shared| shared.ready())
    });
}

#[test]
fn replacement_and_shutdown_retain_the_actual_live_slot_and_late_failures() {
    let mut fixture = Fixture::new();
    let names = fixture.shared().names.clone();
    let replacement = fixture.shared().names.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("retired content-index wake failed");
        }
    });
    assert!(
        fixture
            .1
            .configure_using(true, Some(&names), &[], &wake, |_, _| Ok(()),)
            .is_empty()
    );
    let old = fixture.1.shared().unwrap().clone();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(poll(&mut fixture.1, &names, &[]).is_empty());
    assert!(Arc::ptr_eq(&old, fixture.1.shared().unwrap()));
    let latest = vec!["latest".into()];
    for (enabled, names, excludes) in [
        (true, &names, vec!["superseded".into()]),
        (false, &names, Vec::new()),
        (true, &replacement, latest.clone()),
    ] {
        assert!(
            fixture
                .1
                .configure_using(
                    enabled,
                    Some(names),
                    &excludes,
                    &Wake::new(|_| {}),
                    |_, _| { panic!("An actual-live content slot was bypassed") },
                )
                .is_empty()
        );
    }
    assert!(old.stopped() && fixture.1.is_busy());
    assert!(fixture.1.shared().is_none());
    release_tx.send(()).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let mut notices = Vec::new();
    until(|| {
        let started_tx = started_tx.clone();
        notices.extend(fixture.1.configure_using(
            true,
            Some(&replacement),
            &latest,
            &Wake::new(|_| {}),
            move |shared, rebuild| {
                assert!(shared.excludes.names.contains("latest") && !rebuild);
                started_tx.send(()).unwrap();
                while !shared.stopped() {
                    thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            },
        ));
        fixture.1.shared().is_some()
    });
    started_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(started_rx.try_recv().is_err());
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired content-index wake failed"));
    assert!(Arc::ptr_eq(
        &fixture.1.shared().unwrap().names,
        &replacement
    ));
    assert!(!Arc::ptr_eq(&old, fixture.1.shared().unwrap()));
    assert!(fixture.stop().is_empty());
    assert!(!fixture.1.is_busy() && fixture.1.shared().is_none());
}

#[test]
fn failed_workers_wait_for_explicit_rebuild_instead_of_restarting_each_frame() {
    for failure in 0..4 {
        let mut fixture = Fixture::new();
        let names = fixture.shared().names.clone();
        assert!(
            fixture
                .1
                .configure_using(
                    true,
                    Some(&names),
                    &[],
                    &Wake::new(|_| {}),
                    move |shared, _| match failure {
                        0 => Err("controlled content failure".into()),
                        1 => panic!("controlled content panic"),
                        2 => Ok(()),
                        _ => shared.set_phase(Phase::Failed("specific content failure".into())),
                    },
                )
                .is_empty()
        );
        let old = fixture.1.shared().unwrap().clone();
        let mut notices = Vec::new();
        until(|| {
            notices.extend(poll(&mut fixture.1, &names, &[]));
            !fixture.1.is_busy()
        });
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(matches!(old.phase(), Phase::Failed(_)) && !old.ready());
        assert!(poll(&mut fixture.1, &names, &[]).is_empty());
        assert!(Arc::ptr_eq(&old, fixture.1.shared().unwrap()));
        fixture.1.rebuild();
        assert!(fixture.1.shared().is_none());
        let (ready_tx, ready_rx) = mpsc::channel();
        assert!(
            fixture
                .1
                .configure_using(
                    true,
                    Some(&names),
                    &[],
                    &Wake::new(|_| {}),
                    move |shared, rebuild| {
                        assert!(rebuild);
                        shared.set_phase(Phase::Ready)?;
                        ready_tx.send(()).unwrap();
                        while !shared.stopped() {
                            thread::sleep(Duration::from_millis(1));
                        }
                        Ok(())
                    },
                )
                .is_empty()
        );
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        assert!(fixture.1.shared().unwrap().ready());
        assert!(fixture.stop().is_empty());
    }
}

#[test]
fn production_index_rebuild_exclusions_and_writer_release_use_the_owned_store() {
    let mut fixture = Fixture::new();
    let nested = fixture.0.join("source").join("skip");
    fs::create_dir(&nested).unwrap();
    let nested_file = nested.join("nested.txt");
    fs::write(&nested_file, b"nested needle").unwrap();
    let names = fixture.shared().names.clone();
    let inside = fixture.0.join("source").join("inside.txt");
    let cache = fixture.0.join("content");
    start_real(&mut fixture, &names, &[]);
    let old = fixture.1.shared().unwrap().clone();
    let query = |shared: &Shared, term: &str| {
        let mut paths = shared
            .searcher()
            .unwrap()
            .unwrap()
            .search(&[term.into()], None, 100, &AtomicBool::new(false))
            .unwrap();
        paths.sort();
        paths
    };
    assert_eq!(old.docs.load(Ordering::Relaxed), 2);
    assert_eq!(query(&old, "needle").len(), 2);
    let mut contender = Store::open(&cache).unwrap();
    assert!(
        contender
            .put(
                "must-not-own.txt",
                Stamp { mtime: 1, size: 1 },
                Some("foreign")
            )
            .is_err()
    );
    contender.close().unwrap();
    fs::write(&inside, b"latest inside").unwrap();
    fixture.1.rebuild();
    assert!(old.stopped() && !old.ready());
    until(|| {
        let cache = cache.clone();
        let notices = fixture.1.configure_using(
            true,
            Some(&names),
            &[],
            &Wake::new(|_| {}),
            move |shared, rebuild| worker::run_at(&shared, &cache, rebuild),
        );
        assert!(notices.is_empty(), "{notices:?}");
        fixture.1.shared().is_some_and(|shared| shared.ready())
    });
    assert_eq!(
        query(fixture.1.shared().unwrap(), "latest"),
        [inside.to_string_lossy().to_string()]
    );
    assert_eq!(
        query(fixture.1.shared().unwrap(), "needle"),
        [nested_file.to_string_lossy().to_string()]
    );
    let excludes = vec!["skip".into()];
    let previous = fixture.1.shared().unwrap().clone();
    until(|| {
        let cache = cache.clone();
        let notices = fixture.1.configure_using(
            true,
            Some(&names),
            &excludes,
            &Wake::new(|_| {}),
            move |shared, rebuild| worker::run_at(&shared, &cache, rebuild),
        );
        assert!(notices.is_empty(), "{notices:?}");
        fixture.1.shared().is_some_and(|shared| shared.ready())
    });
    let current = fixture.1.shared().unwrap();
    assert!(previous.stopped() && !Arc::ptr_eq(&previous, current));
    assert_eq!(current.docs.load(Ordering::Relaxed), 1);
    assert!(!current.covers(&nested).unwrap());
    assert!(query(current, "needle").is_empty());
    assert!(fixture.stop().is_empty());
    assert!(!fixture.1.is_busy());
    let mut reopened = Store::open(&cache).unwrap();
    assert_eq!(reopened.state.len(), 1);
    reopened
        .put(
            "released.txt",
            Stamp { mtime: 1, size: 1 },
            Some("writer released"),
        )
        .unwrap();
    reopened.commit().unwrap();
    reopened.close().unwrap();
    assert_eq!(fs::read(&inside).unwrap(), b"latest inside");
    assert_eq!(fs::read(&nested_file).unwrap(), b"nested needle");
}

#[test]
fn real_store_and_wake_failures_release_the_writer_and_preserve_specific_errors() {
    for failure in 0..5 {
        let mut fixture = Fixture::new();
        let names = fixture.shared().names.clone();
        let cache = if matches!(failure, 0 | 4) {
            let blocker = fixture.0.join("blocker");
            fs::write(&blocker, b"owned blocker").unwrap();
            blocker.join("content")
        } else {
            fixture.0.join("content")
        };
        if matches!(failure, 1 | 3) {
            Store::open(&cache).unwrap().close().unwrap();
        }
        let blocked_cache = cache.clone();
        let owner = thread::current().id();
        let calls = AtomicUsize::new(0);
        let wake = Wake::new(move |_| {
            let panic_at = match failure {
                2 | 3 => Some(2),
                4 => Some(0),
                _ => None,
            };
            if thread::current().id() != owner {
                let call = calls.fetch_add(1, Ordering::Relaxed);
                if matches!(failure, 1 | 3) && call == 0 {
                    fs::create_dir(blocked_cache.join("state.bin")).unwrap();
                }
                if panic_at == Some(call) {
                    panic!("controlled content wake failure");
                }
            }
        });
        let output = cache.clone();
        assert!(
            fixture
                .1
                .configure_using(true, Some(&names), &[], &wake, move |shared, rebuild| {
                    worker::run_at(&shared, &output, rebuild)
                },)
                .is_empty()
        );
        let mut notices = Vec::new();
        until(|| {
            notices.extend(poll(&mut fixture.1, &names, &[]));
            !fixture.1.is_busy()
        });
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            notices[0].contains(match failure {
                0 | 4 => "Couldn't open",
                1 | 3 => "Couldn't save",
                _ => "Content indexing panicked",
            }),
            "{notices:?}"
        );
        if matches!(failure, 3 | 4) {
            assert!(
                notices[0].contains("controlled content wake failure"),
                "{notices:?}"
            );
        }
        let shared = fixture.1.shared().unwrap();
        assert!(!shared.ready() && matches!(shared.phase(), Phase::Failed(_)));
        assert!(poll(&mut fixture.1, &names, &[]).is_empty());
        if !matches!(failure, 0 | 4) {
            let mut reopened = if matches!(failure, 1 | 3) {
                fs::remove_dir(cache.join("state.bin")).unwrap();
                Store::rebuild(&cache).unwrap()
            } else {
                Store::open(&cache).unwrap()
            };
            reopened
                .put(
                    "released.txt",
                    Stamp { mtime: 1, size: 1 },
                    Some("writer released"),
                )
                .unwrap();
            reopened.commit().unwrap();
            reopened.close().unwrap();
        }
        assert!(fixture.stop().is_empty());
        assert_eq!(
            fs::read(fixture.0.join("source").join("inside.txt")).unwrap(),
            b"needle inside"
        );
    }
}

#[test]
fn poisoned_state_is_an_explicit_failure_not_a_recovered_snapshot() {
    use crate::search::{Engines, SearchOptions, SearchRequest, run_best};

    let fixture = Fixture::new();
    let shared = Arc::new(fixture.shared());
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _guard = shared.status.lock().unwrap();
            panic!("poison owned content state");
        }))
        .is_err()
    );
    assert!(matches!(shared.phase(), Phase::Failed(error) if error.contains("poisoned")));
    assert!(shared.searcher().is_err());
    assert!(shared.current().is_err());
    assert!(shared.covers(&fixture.0.join("source")).is_err());
    assert!(!shared.ready() && shared.stopped());
    assert!(shared.fail("cannot write poisoned state".into()).is_err());
    let request = SearchRequest::new(SearchOptions {
        root: fixture.0.join("source"),
        content_pattern: "needle".into(),
        ..SearchOptions::default()
    })
    .unwrap();
    let report = run_best(
        request,
        Engines {
            content: Some(shared),
            ..Engines::default()
        },
        &AtomicBool::new(false),
    );
    assert!(!report.indexed);
    assert_eq!(report.results.len(), 1);
    assert_eq!(
        report.results[0].path,
        fixture.0.join("source").join("inside.txt")
    );
    assert!(
        report
            .note
            .is_some_and(|note| note.contains("poisoned") && note.contains("directly"))
    );
}

#[test]
fn failed_commit_cannot_be_overwritten_by_ready() {
    for fail in [false, true] {
        let fixture = Fixture::new();
        let shared = fixture.shared();
        let cache = fixture.0.join("content");
        let mut store = Store::open(&cache).unwrap();
        store
            .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
            .unwrap();
        if fail {
            fs::create_dir(cache.join("state.bin")).unwrap();
        }
        let result = finish(&shared, &mut store);
        if fail {
            assert!(result.is_err());
            assert!(
                matches!(shared.phase(), Phase::Failed(error) if error.contains("Couldn't save")),
                "A failed durable commit must not become Ready"
            );
            assert!(!shared.ready());
            assert_eq!(shared.changes.load(Ordering::Relaxed), 0);
        } else {
            result.unwrap();
            assert!(shared.ready());
            assert_eq!(shared.changes.load(Ordering::Relaxed), 1);
        }
        store.close().unwrap();
    }
}

#[test]
fn queries_outside_the_real_name_index_are_walked_instead_of_missing_matches() {
    use crate::search::{Engines, SearchOptions, SearchRequest, run_best};

    let fixture = Fixture::new();
    let shared = Arc::new(fixture.shared());
    let inside = fixture.0.join("source").join("inside.txt");
    let outside = fixture.0.join("outside");
    fs::create_dir(&outside).unwrap();
    let expected = outside.join("outside.txt");
    fs::write(&expected, b"needle outside").unwrap();
    let mut store = Store::open(&fixture.0.join("content")).unwrap();
    store
        .put(
            &inside.to_string_lossy(),
            stamp_of(&fs::metadata(&inside).unwrap()),
            Some("needle inside"),
        )
        .unwrap();
    store.commit().unwrap();
    shared.status().unwrap().searcher = Some(store.reader());
    shared.set_phase(Phase::Ready).unwrap();
    for (root, path, indexed) in [
        (inside.parent().unwrap().to_path_buf(), inside.clone(), true),
        (outside, expected.clone(), false),
    ] {
        let request = SearchRequest::new(SearchOptions {
            root,
            content_pattern: "needle".into(),
            ..SearchOptions::default()
        })
        .unwrap();
        let report = run_best(
            request,
            Engines {
                content: Some(shared.clone()),
                ..Engines::default()
            },
            &AtomicBool::new(false),
        );
        assert_eq!(report.results.len(), 1, "{report:?}");
        assert_eq!(report.results[0].path, path);
        assert_eq!(report.indexed, indexed);
    }
    assert!(!shared.covers(&inside).unwrap());
    assert!(!shared.covers(&fixture.0).unwrap());
    assert_eq!(fs::read(expected).unwrap(), b"needle outside");
}

#[test]
fn splits_content_terms() {
    let (t, r) = split_query(r#"ext:pdf content:budget  report content:"next year" x"#);
    assert_eq!(t, ["budget", "next year"]);
    assert_eq!(r, "ext:pdf report x");
    let (t, r) = split_query("mycontent:x Content:Y");
    assert_eq!(t, ["Y"]);
    assert_eq!(r, "mycontent:x");
    assert_eq!(
        field_terms(r#"alpha "two words" beta"#),
        ["alpha", "two words", "beta"]
    );
    assert_eq!(
        index_terms(&["budg".into(), "a b".into()]),
        ["budg*", "a b"]
    );
    assert!(text_matches(
        "The Budget Plan",
        &["budget".into(), "pl*".into()]
    ));
}

#[test]
fn excludes_names_and_paths() {
    let e = Excludes::new(&[
        "node_modules".into(),
        r"?:\Windows".into(),
        r"D:\Junk\".into(),
    ]);
    assert!(e.names.contains("node_modules"));
    assert!(e.excluded_path(r"c:\windows"));
    assert!(e.excluded_path(r"e:\windows\system32"));
    assert!(!e.excluded_path(r"c:\windowsapps"));
    assert!(e.excluded_path(r"d:\junk\a"));
    assert!(!e.excluded_path(r"c:\junk"));
}
