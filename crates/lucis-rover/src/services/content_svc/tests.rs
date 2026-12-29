use super::*;
use lucis_rover_content::store::{Stamp, Store};
use std::{
    fs,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{atomic::AtomicBool, mpsc},
    time::SystemTime,
};
use worker::{finish, stamp_of};

const TIMEOUT: Duration = Duration::from_secs(30);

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
    assert!(start_pass(fixture, names, excludes).ready());
}

fn start_pass(
    fixture: &mut Fixture,
    names: &Arc<index_svc::Shared>,
    excludes: &[String],
) -> Arc<Shared> {
    let cache = fixture.0.join("content");
    let notices = fixture.1.configure_using(
        true,
        Some(names),
        excludes,
        &Wake::new(|_| {}),
        move |shared, rebuild| worker::run_at(&shared, &cache, rebuild),
    );
    assert!(notices.is_empty(), "{notices:?}");
    let shared = fixture.1.shared().unwrap().clone();
    until(|| {
        let notices = poll(&mut fixture.1, names, excludes);
        assert!(notices.is_empty(), "{notices:?}");
        !matches!(
            shared.phase(),
            Phase::Starting | Phase::Waiting | Phase::Indexing
        )
    });
    shared
}

fn indexed_paths(shared: &Shared, term: &str) -> Vec<String> {
    let mut paths = shared
        .searcher()
        .unwrap()
        .unwrap()
        .search(&[term.into()], None, 100, &AtomicBool::new(false))
        .unwrap();
    paths.sort();
    paths
}

fn watched_same_stamp_change(preserve_timestamp: bool, alias: bool) {
    use std::{os::windows::fs::OpenOptionsExt, time::UNIX_EPOCH};

    let mut fixture = Fixture::new();
    let source = fixture.0.join("source");
    let changed = source.join("changed");
    let kept = source.join("kept");
    fs::create_dir(&changed).unwrap();
    fs::create_dir(&kept).unwrap();
    let path = changed.join("body.txt");
    let unrelated = kept.join("unrelated.txt");
    fs::write(&path, b"before inside").unwrap();
    fs::write(&unrelated, b"unrelated body").unwrap();
    if alias {
        fs::hard_link(&path, kept.join("alias.unindexed")).unwrap();
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 5;
    let original = UNIX_EPOCH + Duration::from_secs(seconds) + Duration::from_millis(100);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(original))
        .unwrap();
    let names = fixture.shared().names.clone();
    let shared = start_pass(&mut fixture, &names, &[]);
    assert!(shared.ready(), "{:?}", shared.phase());
    let revision = shared.revision();
    assert_eq!(
        indexed_paths(&shared, "before"),
        [path.to_string_lossy().into_owned()]
    );
    let before = stamp_of(&fs::metadata(&path).unwrap()).unwrap();
    let _unrelated_lease = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&unrelated)
        .unwrap();
    fs::write(&path, b"latest inside").unwrap();
    let modified = original
        + if preserve_timestamp {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        };
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert_eq!(stamp_of(&fs::metadata(&path).unwrap()).unwrap(), before);
    names.refresh_fixture(&path).unwrap();
    let expected = shared.name_revision();
    let deadline = Instant::now() + Duration::from_secs(30);
    while shared.status().unwrap().completed != Some(expected) {
        let notices = poll(&mut fixture.1, &names, &[]);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(
            Instant::now() < deadline,
            "The changed name revision was not acknowledged: {:?}",
            shared.phase()
        );
        thread::sleep(Duration::from_millis(2));
    }
    assert!(shared.ready(), "{:?}", shared.phase());
    assert_eq!(
        indexed_paths(&shared, "latest"),
        [path.to_string_lossy().into_owned()],
        "A watched same-stamp edit must replace the cached body"
    );
    assert!(indexed_paths(&shared, "before").is_empty());
    assert_eq!(shared.done.load(Ordering::Relaxed), 1);
    assert_eq!(shared.queued.load(Ordering::Relaxed), 1);
    let scopes = shared.try_changes_since(revision, &kept).unwrap().unwrap();
    assert!(scopes.affects(&changed));
    assert_eq!(
        scopes.affects(&kept),
        alias,
        "Ordinary commits stay local; native hard-link aliases require a global refresh"
    );
    assert_eq!(
        indexed_paths(&shared, "unrelated"),
        [unrelated.to_string_lossy().into_owned()]
    );
}

#[test]
fn watched_same_size_same_second_edits_refresh_only_the_affected_source() {
    watched_same_stamp_change(false, false);
}

#[test]
fn watched_metadata_preserving_edits_refresh_only_the_affected_source() {
    watched_same_stamp_change(true, false);
}

#[test]
fn watched_hard_link_edits_retain_the_global_query_refresh_fallback() {
    watched_same_stamp_change(true, true);
}

#[test]
fn stopped_same_stamp_refresh_durably_invalidates_the_unread_body() {
    use std::sync::{OnceLock, Weak};

    let mut fixture = Fixture::new();
    let path = fixture.0.join("source").join("inside.txt");
    let cache_dir = fixture.0.join("content");
    let names = fixture.shared().names.clone();
    let handoff = Arc::new(OnceLock::<Weak<Shared>>::new());
    let armed = Arc::new(AtomicBool::new(false));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let inspect = handoff.clone();
    let gate = armed.clone();
    let wake = Wake::new(move |_| {
        if gate.load(Ordering::Acquire)
            && inspect
                .get()
                .and_then(Weak::upgrade)
                .is_some_and(|shared| shared.docs.load(Ordering::Acquire) == 0)
            && gate.swap(false, Ordering::AcqRel)
        {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let directory = cache_dir.clone();
    let notices =
        fixture
            .1
            .configure_using(true, Some(&names), &[], &wake, move |shared, rebuild| {
                assert!(handoff.set(Arc::downgrade(&shared)).is_ok());
                worker::run_at(&shared, &directory, rebuild)
            });
    assert!(notices.is_empty(), "{notices:?}");
    let shared = fixture.1.shared().unwrap().clone();
    until(|| shared.ready());
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, b"latest inside").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    armed.store(true, Ordering::Release);
    names.refresh_fixture(&path).unwrap();
    entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    fixture.1.shutdown();
    release_tx.send(()).unwrap();
    assert!(fixture.stop().is_empty());
    assert!(!fixture.1.is_busy());
    let cache = Store::open(&cache_dir).unwrap();
    assert!(
        !cache
            .state
            .contains_key(&path.to_string_lossy().to_lowercase()),
        "Unprocessed same-stamp work must survive a fresh name-index restart"
    );
    cache.close().unwrap();
    let fresh_names = fixture.shared().names.clone();
    start_real(&mut fixture, &fresh_names, &[]);
    let shared = fixture.1.shared().unwrap();
    assert_eq!(
        indexed_paths(shared, "latest"),
        [path.to_string_lossy().into_owned()]
    );
    assert!(indexed_paths(shared, "needle").is_empty());
}

#[test]
#[ignore = "read-only retained 100k-file corpus; set LUCIS_ROVER_OWNED_100K explicitly"]
fn retained_owned_100k_keeps_a_single_watched_body_refresh_scoped() {
    let mut fixture = Fixture::new();
    let source = PathBuf::from(
        std::env::var_os("LUCIS_ROVER_OWNED_100K")
            .expect("Provide the explicitly owned, empty-file performance corpus"),
    );
    let started = Instant::now();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&source),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    assert!(built.issues.note().is_none());
    let build_ms = started.elapsed().as_millis();
    let mut store = Store::open(&fixture.0.join("content")).unwrap();
    let mut first = None;
    let mut count = 0;
    for id in 0..built.index.len() as u32 {
        let rec = built.index.rec(id);
        if rec.flags & (F_DIR | lucis_rover_index::store::F_DELETED) != 0 {
            continue;
        }
        assert_eq!(rec.size, 0, "The retained corpus must contain empty files");
        assert!(extract::wanted(built.index.name(id), 0));
        let path = built.index.path(id);
        first.get_or_insert_with(|| PathBuf::from(&path));
        store
            .put(
                &path,
                Stamp {
                    mtime: rec.mtime,
                    size: 0,
                },
                None,
            )
            .unwrap();
        count += 1;
    }
    assert_eq!(count, 100_000);
    store.commit().unwrap();
    store.close().unwrap();
    let primed_ms = started.elapsed().as_millis();
    let names = index_svc::Shared::fixture(built.index);
    let shared = start_pass(&mut fixture, &names, &[]);
    assert!(shared.ready(), "{:?}", shared.phase());
    assert_eq!(shared.done.load(Ordering::Relaxed), 0);
    let refresh = Instant::now();
    names.refresh_fixture(&first.unwrap()).unwrap();
    let event_ms = refresh.elapsed().as_millis();
    let expected = shared.name_revision();
    let deadline = Instant::now() + Duration::from_secs(30);
    while shared.status().unwrap().completed != Some(expected) {
        assert!(poll(&mut fixture.1, &names, &[]).is_empty());
        assert!(Instant::now() < deadline, "Scoped performance pass stalled");
        thread::sleep(Duration::from_millis(2));
    }
    assert!(shared.ready(), "{:?}", shared.phase());
    assert_eq!(shared.queued.load(Ordering::Relaxed), 1);
    assert_eq!(shared.done.load(Ordering::Relaxed), 1);
    println!(
        "owned_100k files={count} build_ms={build_ms} prime_through_ms={primed_ms} event_rescan_ms={event_ms} refresh_including_maintenance_wait_ms={} bodies_read=1",
        refresh.elapsed().as_millis()
    );
}

#[test]
fn corrupt_sources_retain_readable_siblings_and_retry_without_replaying_successes() {
    let mut fixture = Fixture::new();
    let source = fixture.0.join("source");
    let broken = source.join("broken.docx");
    fs::write(&broken, b"not a zip").unwrap();
    let names = fixture.shared().names.clone();
    let shared = start_pass(&mut fixture, &names, &[]);
    assert_eq!(
        indexed_paths(&shared, "needle"),
        [source.join("inside.txt").to_string_lossy().into_owned()]
    );
    assert!(!shared.ready() && !shared.stopped() && fixture.1.is_busy());
    assert_eq!(shared.done.load(Ordering::Relaxed), 2);
    assert!(format!("{:?}", shared.phase()).contains("broken.docx"));
    let cache = Store::open(&fixture.0.join("content")).unwrap();
    assert!(
        !cache
            .state
            .contains_key(&broken.to_string_lossy().to_lowercase())
    );
    cache.close().unwrap();

    let mut repaired = zip::ZipWriter::new(fs::File::create(&broken).unwrap());
    repaired
        .start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    repaired
        .write_all(b"<document><p><t>needle repaired</t></p></document>")
        .unwrap();
    repaired.finish().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !shared.ready() {
        let notices = poll(&mut fixture.1, &names, &[]);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(
            Instant::now() < deadline,
            "A repaired source was never retried"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let mut expected = [
        broken.to_string_lossy().into_owned(),
        source.join("inside.txt").to_string_lossy().into_owned(),
    ];
    expected.sort();
    assert_eq!(indexed_paths(&shared, "needle"), expected);
    assert_eq!(shared.done.load(Ordering::Relaxed), 1);
    assert_eq!(shared.queued.load(Ordering::Relaxed), 1);
}

#[test]
fn unknown_name_metadata_does_not_make_a_cached_source_permanently_unchanged() {
    use lucis_rover_index::store::{FsEntry, Index, UNKNOWN_SIZE};

    let mut fixture = Fixture::new();
    let source = fixture.0.join("source");
    let path = source.join("inside.txt");
    let mut cache = Store::open(&fixture.0.join("content")).unwrap();
    cache
        .put(
            &path.to_string_lossy(),
            stamp_of(&fs::metadata(&path).unwrap()).unwrap(),
            Some("needle inside"),
        )
        .unwrap();
    cache.commit().unwrap();
    cache.close().unwrap();
    fs::write(&path, b"latest inside").unwrap();
    let mut index = Index::new();
    let root = index.add_root(&source.to_string_lossy());
    index.add(
        root,
        &FsEntry {
            name: "inside.txt".into(),
            flags: 0,
            size: UNKNOWN_SIZE,
            mtime: 0,
            ctime: 0,
        },
    );
    let names = index_svc::Shared::fixture(index);
    let shared = start_pass(&mut fixture, &names, &[]);
    assert_eq!(
        indexed_paths(&shared, "latest"),
        [path.to_string_lossy().into_owned()]
    );
    assert!(indexed_paths(&shared, "needle").is_empty());
}

#[test]
fn a_changed_name_snapshot_cannot_keep_old_content_coverage_ready() {
    use crate::search::{Engines, SearchOptions, SearchRequest, run_best};

    let fixture = Fixture::new();
    let shared = Arc::new(fixture.shared());
    let path = fixture.0.join("source").join("inside.txt");
    let mut cache = Store::open(&fixture.0.join("content")).unwrap();
    cache
        .put(
            &path.to_string_lossy(),
            stamp_of(&fs::metadata(&path).unwrap()).unwrap(),
            Some("needle inside"),
        )
        .unwrap();
    cache.commit().unwrap();
    shared.status().unwrap().searcher = Some(cache.reader());
    shared.set_phase(Phase::Ready).unwrap();
    assert!(shared.ready());
    fs::write(&path, b"latest inside").unwrap();
    shared.names.changes.fetch_add(1, Ordering::Relaxed);
    let request = SearchRequest::new(SearchOptions {
        root: path.parent().unwrap().to_path_buf(),
        content_pattern: "latest".into(),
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
    cache.close().unwrap();
    assert_eq!(report.results.len(), 1, "{report:?}");
    assert_eq!(report.results[0].path, path);
    assert!(!shared.ready() && !report.indexed);
}

#[test]
fn uncacheable_modification_times_are_explicit_and_do_not_discard_readable_siblings() {
    let mut fixture = Fixture::new();
    let source = fixture.0.join("source");
    let path = source.join("earlier.txt");
    fs::write(&path, b"earlier needle").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(
            fs::FileTimes::new().set_modified(
                SystemTime::UNIX_EPOCH
                    .checked_sub(Duration::from_secs(1))
                    .unwrap(),
            ),
        )
        .unwrap();
    let names = fixture.shared().names.clone();
    let shared = start_pass(&mut fixture, &names, &[]);
    assert!(
        !shared.ready(),
        "An unavailable stamp became complete coverage"
    );
    assert!(!shared.stopped());
    assert!(format!("{:?}", shared.phase()).contains("earlier.txt"));
    assert_eq!(
        indexed_paths(&shared, "needle"),
        [source.join("inside.txt").to_string_lossy().into_owned()]
    );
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
    for (fail, changed) in [(false, false), (true, false), (false, true)] {
        let fixture = Fixture::new();
        let shared = fixture.shared();
        let cache = fixture.0.join("content");
        let mut store = Store::open(&cache).unwrap();
        shared.status().unwrap().searcher = Some(store.reader());
        store
            .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
            .unwrap();
        if fail {
            fs::create_dir(cache.join("state.bin")).unwrap();
        }
        let revision = shared.name_revision();
        if changed {
            shared.names.changes.fetch_add(1, Ordering::Relaxed);
        }
        let result = finish(
            &shared,
            &mut store,
            &mut PendingPaths::default(),
            revision,
            None,
        );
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
            assert_eq!(shared.ready(), !changed);
            assert_eq!(shared.changes.load(Ordering::Relaxed), 1);
            assert_eq!(indexed_paths(&shared, "needle"), ["owned.txt"]);
        }
        store.close().unwrap();
    }
}

#[test]
fn poisoned_commit_history_is_an_explicit_scope_error_not_an_empty_delta() {
    let fixture = Fixture::new();
    let shared = fixture.shared();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _guard = shared.history.lock().unwrap();
            panic!("poison owned content revision history");
        }))
        .is_err()
    );
    let error = shared
        .try_changes_since((0, 0), &fixture.0.join("source"))
        .err()
        .unwrap();
    assert!(error.contains("revision-history") && error.contains("poisoned"));
    let mut paths = PendingPaths::default();
    paths.insert(fixture.0.join("source").join("inside.txt"));
    assert!(shared.publish_changes(paths).is_err());
    assert_eq!(shared.revision(), (0, 0));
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
            stamp_of(&fs::metadata(&inside).unwrap()).unwrap(),
            Some("needle inside"),
        )
        .unwrap();
    store.commit().unwrap();
    shared.status().unwrap().searcher = Some(store.reader());
    shared.set_phase(Phase::Ready).unwrap();
    for (root, path, indexed) in [
        (
            inside.parent().unwrap().to_path_buf(),
            inside.clone(),
            false,
        ),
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
fn unknown_extensions_cannot_make_an_indexed_text_search_omit_readable_sources() {
    let mut fixture = Fixture::new();
    fs::write(
        fixture.0.join("source").join("mystery.odd"),
        b"needle in an unindexed extension",
    )
    .unwrap();
    assert_indexed_matches_walk(&mut fixture, "needle", &[], 2);
}

#[test]
fn excluded_descendants_are_not_claimed_as_complete_indexed_text_coverage() {
    let mut fixture = Fixture::new();
    let skipped = fixture.0.join("source").join("skip");
    fs::create_dir(&skipped).unwrap();
    fs::write(skipped.join("notes.txt"), b"needle in an excluded folder").unwrap();
    assert_indexed_matches_walk(&mut fixture, "needle", &["skip".into()], 2);
}

#[test]
fn indexed_prefixes_cannot_hide_a_literal_match_in_bounded_full_plain_text() {
    let mut fixture = Fixture::new();
    let text = format!(
        "{}needle after the prefix",
        "a ".repeat(extract::MAX_CHARS / 2)
    );
    fs::write(fixture.0.join("source").join("long.txt"), text).unwrap();
    assert_indexed_matches_walk(&mut fixture, "needle", &[], 2);
}

#[test]
fn an_indexed_word_prefix_does_not_replace_literal_substring_matching() {
    let mut fixture = Fixture::new();
    fs::write(fixture.0.join("source").join("notes.txt"), b"befriended").unwrap();
    assert_indexed_matches_walk(&mut fixture, "friend", &[], 1);
}

#[test]
fn indexed_independent_words_do_not_replace_a_literal_phrase() {
    let mut fixture = Fixture::new();
    fs::write(fixture.0.join("source").join("notes.txt"), b"two one").unwrap();
    assert_indexed_matches_walk(&mut fixture, "one two", &[], 0);
}

#[test]
fn full_index_candidate_batches_do_not_replace_actual_result_limits() {
    use crate::search::{Engines, SearchOptions, SearchRequest, run_best};

    let mut fixture = Fixture::new();
    let source = fixture.0.join("source");
    for id in 0..1_000 {
        fs::write(source.join(format!("part-{id:04}.txt")), b"needle").unwrap();
    }
    let names = fixture.shared().names.clone();
    start_real(&mut fixture, &names, &[]);
    let report = run_best(
        SearchRequest::new(SearchOptions {
            root: source,
            content_pattern: "needle".into(),
            ..SearchOptions::default()
        })
        .unwrap(),
        Engines {
            content: fixture.1.shared().cloned(),
            ..Engines::default()
        },
        &AtomicBool::new(false),
    );
    assert!(
        !report.indexed && report.truncated && !report.cancelled,
        "{report:?}"
    );
    assert_eq!(report.error_count, 0, "{report:?}");
    assert_eq!(report.results.len(), 1_000);
    for result in report.results {
        assert!(fs::read_to_string(result.path).unwrap().contains("needle"));
    }
}

fn assert_indexed_matches_walk(
    fixture: &mut Fixture,
    pattern: &str,
    excludes: &[String],
    expected: usize,
) {
    use crate::search::{Engines, SearchOptions, SearchRequest, run, run_best};

    let names = fixture.shared().names.clone();
    start_real(fixture, &names, excludes);
    let request = SearchRequest::new(SearchOptions {
        root: fixture.0.join("source"),
        content_pattern: pattern.into(),
        ..SearchOptions::default()
    })
    .unwrap();
    let direct = run(request.clone(), &AtomicBool::new(false));
    assert_eq!(direct.results.len(), expected, "{direct:?}");
    assert_eq!(direct.error_count, 0, "{direct:?}");
    let indexed = run_best(
        request,
        Engines {
            content: fixture.1.shared().cloned(),
            ..Engines::default()
        },
        &AtomicBool::new(false),
    );
    let paths = |report: &crate::search::SearchReport| {
        report
            .results
            .iter()
            .map(|result| result.path.clone())
            .collect::<HashSet<_>>()
    };
    assert_eq!(
        paths(&indexed),
        paths(&direct),
        "Indexed literal results changed the requested scope or matching semantics: {indexed:?}"
    );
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

#[test]
fn a_busy_writer_lock_is_read_only_without_errors_and_taken_over_when_released() {
    let mut fixture = Fixture::new();
    let names = fixture.shared().names.clone();
    let cache = fixture.0.join("content");
    let mut other = Store::open(&cache).unwrap();
    other
        .put("other.txt", Stamp { mtime: 1, size: 1 }, Some("foreign"))
        .unwrap();
    other.commit().unwrap();

    let shared = start_pass(&mut fixture, &names, &[]);
    assert_eq!(shared.phase(), Phase::Elsewhere);
    assert_eq!(indexed_paths(&shared, "foreign"), ["other.txt"]);
    // Another process's commits become searchable here, still with no notice.
    other
        .put("later.txt", Stamp { mtime: 2, size: 1 }, Some("later"))
        .unwrap();
    other.commit().unwrap();
    until(|| {
        let notices = poll(&mut fixture.1, &names, &[]);
        assert!(notices.is_empty(), "{notices:?}");
        indexed_paths(&shared, "later") == ["later.txt"]
    });
    assert_eq!(shared.phase(), Phase::Elsewhere);

    other.close().unwrap();
    let inside = fixture.0.join("source").join("inside.txt");
    until(|| {
        let notices = poll(&mut fixture.1, &names, &[]);
        assert!(notices.is_empty(), "{notices:?}");
        shared.ready()
    });
    assert_eq!(
        indexed_paths(&shared, "needle"),
        [inside.to_string_lossy().to_string()]
    );
    // The writer that took over compares with its own name index: the other process's
    // entry has no file behind it here, so it is removed like any deleted file.
    assert!(indexed_paths(&shared, "foreign").is_empty());
    assert!(fixture.stop().is_empty());
}
