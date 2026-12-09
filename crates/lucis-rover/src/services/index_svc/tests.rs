use super::*;
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    time::SystemTime,
};

const TIMEOUT: Duration = Duration::from_secs(8);

struct Fixture {
    root: PathBuf,
    model: IndexService,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-name-service-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            model: IndexService::default(),
        }
    }

    fn stop(&mut self) -> Vec<String> {
        self.model.shutdown();
        let deadline = Instant::now() + TIMEOUT;
        let mut notices = Vec::new();
        while self.model.is_busy() && Instant::now() < deadline {
            notices.extend(self.model.configure(false, false, &Wake::new(|_| {})));
            thread::sleep(Duration::from_millis(1));
        }
        notices
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for error in self.stop() {
            eprintln!("Owned name-service shutdown: {error}");
        }
        if self.model.is_busy() {
            eprintln!(
                "Retaining active name-service fixture: {}",
                self.root.display()
            );
        } else if let Err(error) = lucis_rover_ops::platform::remove_all(&self.root) {
            eprintln!("Owned name-service fixture cleanup failed: {error}");
        }
    }
}

fn poll(model: &mut IndexService) -> Vec<String> {
    model.configure_using(true, false, &Wake::new(|_| {}), |_, _| {
        panic!("An unchanged or failed name service restarted")
    })
}

fn wait(model: &mut IndexService, ready: impl Fn(&IndexService) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let errors = poll(model);
        assert!(errors.is_empty(), "{errors:?}");
        if ready(model) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Name-service condition did not settle"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacement_name_owners_cannot_reuse_a_different_snapshots_revision() {
    let fixture = Fixture::new();
    let first = fixture.root.join("first.txt");
    fs::write(&first, b"first body").unwrap();
    let build = || {
        lucis_rover_index::walk::build(
            std::slice::from_ref(&fixture.root),
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap()
        .index
    };
    let before = Shared::fixture(build());
    fs::remove_file(first).unwrap();
    fs::write(fixture.root.join("second.txt"), b"replacement body").unwrap();
    let after = Shared::fixture(build());
    let old = before.read_changes(None).unwrap();
    let new = after.read_changes(None).unwrap();
    assert!(
        old.revision != new.revision,
        "Different source owners/snapshots must not reuse an old query cursor"
    );
}

#[test]
fn unknown_and_reparse_query_roots_keep_conservative_scope_fallbacks() {
    use lucis_rover_index::store::{F_DIR, F_REPARSE, FsEntry, UNKNOWN_SIZE};

    let fixture = Fixture::new();
    let changed = fixture.root.join("changed.txt");
    fs::write(&changed, b"source").unwrap();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&fixture.root),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let shared = Shared::fixture(built.index);
    let before = shared.read_changes(None).unwrap().revision;
    {
        let mut index = shared.write().unwrap();
        let root = index.lookup(&index_path(&fixture.root)).unwrap();
        let mut entries = lucis_rover_index::walk::read_entries(&fixture.root).unwrap();
        entries.push(FsEntry {
            name: "alias".into(),
            flags: F_DIR | F_REPARSE,
            size: UNKNOWN_SIZE,
            mtime: 0,
            ctime: 0,
        });
        index.rescan_dir(root, &entries);
        let mut paths = PendingPaths::default();
        paths.insert(changed);
        shared.publish_changes(paths).unwrap();
    }
    for root in [fixture.root.join("alias"), fixture.root.join("not-indexed")] {
        assert!(
            shared
                .try_changes_since(before, &root)
                .unwrap()
                .unwrap()
                .affects(&root),
            "An uncertain root must not suppress a previously global refresh"
        );
    }
    let before = shared.read_changes(None).unwrap().revision;
    {
        let _index = shared.write().unwrap();
        let mut paths = PendingPaths::default();
        paths.insert(PathBuf::from(r"C:\unmapped-source-alias\body.txt"));
        shared.publish_changes(paths).unwrap();
    }
    assert!(
        shared
            .try_changes_since(before, &fixture.root)
            .unwrap()
            .unwrap()
            .affects(&fixture.root),
        "An unmapped event parent must not be assumed unrelated to a known root"
    );
}

#[test]
fn settings_coalesce_until_actual_exit_and_retired_failures_survive_shutdown() {
    let mut fixture = Fixture::new();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("retired name-index wake failed");
        }
    });
    assert!(
        fixture
            .model
            .configure_using(true, false, &wake, |_, _| Ok(()))
            .is_empty()
    );
    let old = fixture.model.shared().unwrap().clone();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    for (enabled, admin) in [(false, false), (true, true), (true, false)] {
        assert!(
            fixture
                .model
                .configure_using(enabled, admin, &Wake::new(|_| {}), |_, _| {
                    panic!("An actual-live name-index slot was bypassed")
                })
                .is_empty()
        );
    }
    assert!(old.stopped() && fixture.model.is_busy());
    assert!(fixture.model.shared().is_none());
    release_tx.send(()).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let mut notices = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    while fixture.model.shared().is_none() {
        let started_tx = started_tx.clone();
        notices.extend(fixture.model.configure_using(
            true,
            false,
            &Wake::new(|_| {}),
            move |shared, admin| {
                started_tx.send(admin).unwrap();
                while !shared.stopped() {
                    thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            },
        ));
        assert!(Instant::now() < deadline, "Replacement did not start");
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!started_rx.recv_timeout(TIMEOUT).unwrap());
    assert!(started_rx.try_recv().is_err());
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired name-index wake failed"));
    assert!(!Arc::ptr_eq(&old, fixture.model.shared().unwrap()));
    assert!(fixture.stop().is_empty());
    assert!(!fixture.model.is_busy() && fixture.model.shared().is_none());
}

#[test]
fn failed_or_unexpected_workers_keep_snapshots_and_never_restart_each_frame() {
    for failure in 0..3 {
        let mut fixture = Fixture::new();
        assert!(
            fixture
                .model
                .configure_using(true, false, &Wake::new(|_| {}), move |shared, _| {
                    let mut index = Index::new();
                    index.add_root("accepted snapshot");
                    shared.swap(index)?;
                    match failure {
                        0 => Err("controlled name-index failure".into()),
                        1 => panic!("controlled name-index panic"),
                        _ => Ok(()),
                    }
                })
                .is_empty()
        );
        let deadline = Instant::now() + TIMEOUT;
        let mut notices = Vec::new();
        while fixture.model.is_busy() {
            notices.extend(poll(&mut fixture.model));
            assert!(Instant::now() < deadline, "Failed worker did not exit");
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(notices.len(), 1);
        let shared = fixture.model.shared().unwrap();
        assert!(matches!(shared.phase(), Phase::Failed(_)));
        assert_eq!(shared.read().unwrap().live(), 1);
        assert!(poll(&mut fixture.model).is_empty());
        assert!(!fixture.model.is_busy());
        fixture.model.configure(false, false, &Wake::new(|_| {}));
        let (ready_tx, ready_rx) = mpsc::channel();
        assert!(
            fixture
                .model
                .configure_using(true, false, &Wake::new(|_| {}), move |shared, _| {
                    shared.set_phase(Phase::Ready)?;
                    ready_tx.send(()).unwrap();
                    while !shared.stopped() {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Ok(())
                })
                .is_empty()
        );
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(fixture.model.shared().unwrap().phase(), Phase::Ready);
        assert!(fixture.stop().is_empty());
    }
}

#[test]
fn production_build_watch_overflow_and_cache_remain_within_the_owned_root() {
    let mut fixture = Fixture::new();
    let root = fixture.root.join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("first.txt"), b"first").unwrap();
    fs::write(fixture.root.join("outside.txt"), b"never indexed").unwrap();
    let cache = fixture.root.join("cache").join("index.bin");
    let input = root.clone();
    let output = cache.clone();
    assert!(
        fixture
            .model
            .configure_using(true, false, &Wake::new(|_| {}), move |shared, admin| {
                worker::run_at(shared, admin, vec![input], Some(output))
            })
            .is_empty()
    );
    wait(&mut fixture.model, |model| {
        model.shared().unwrap().phase() == Phase::Ready && cache.is_file()
    });
    let shared = fixture.model.shared().unwrap().clone();
    assert!(shared.note().is_none(), "{:?}", shared.note());
    assert!(
        shared
            .read()
            .unwrap()
            .lookup(&index_path(&fixture.root.join("outside.txt")))
            .is_none()
    );
    let added = root.join("added.txt");
    fs::write(&added, b"added").unwrap();
    wait(&mut fixture.model, |model| {
        model
            .shared()
            .unwrap()
            .read()
            .unwrap()
            .lookup(&index_path(&added))
            .is_some()
    });
    let epoch = shared.epoch.load(Ordering::Relaxed);
    let overflow = root.join("after-overflow.txt");
    shared.overflow.store(true, Ordering::Relaxed);
    fs::write(&overflow, b"full rebuild").unwrap();
    wait(&mut fixture.model, |_| {
        shared.epoch.load(Ordering::Relaxed) != epoch
            && shared.phase() == Phase::Ready
            && shared
                .read()
                .unwrap()
                .lookup(&index_path(&overflow))
                .is_some()
    });
    assert!(fixture.stop().is_empty());
    assert!(!fixture.model.is_busy());
    let saved = lucis_rover_index::cache::load(&cache).unwrap();
    assert!(saved.lookup(&index_path(&added)).is_some());
    assert!(saved.lookup(&index_path(&overflow)).is_some());
    assert!(saved.lookup(&index_path(&fixture.root)).is_none());
    assert_eq!(
        fs::read(fixture.root.join("outside.txt")).unwrap(),
        b"never indexed"
    );
}

#[test]
fn cache_and_watcher_failures_are_persistent_diagnostics_not_silent_defaults() {
    for scenario in 0..3 {
        let mut fixture = Fixture::new();
        let data = fixture.root.join("data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("note.txt"), b"owned").unwrap();
        let mut cache = fixture.root.join("index.bin");
        let root = if scenario == 0 {
            fs::write(&cache, b"not an index").unwrap();
            data
        } else if scenario == 1 {
            let blocker = fixture.root.join("blocker");
            fs::write(&blocker, b"keep blocker").unwrap();
            cache = blocker.join("index.bin");
            data
        } else {
            fixture.root.join("missing")
        };
        assert!(
            fixture
                .model
                .configure_using(true, false, &Wake::new(|_| {}), move |shared, admin| {
                    worker::run_at(shared, admin, vec![root], Some(cache))
                })
                .is_empty()
        );
        let expected = match scenario {
            0 => "Couldn't load",
            1 => "Couldn't save",
            _ => "Live file-name indexing is unavailable",
        };
        wait(&mut fixture.model, |model| {
            let shared = model.shared().unwrap();
            shared.phase() == Phase::Ready
                && shared.note().is_some_and(|note| note.contains(expected))
        });
        let note = fixture.model.shared().unwrap().note().unwrap();
        assert!(note.contains(expected), "{note}");
        assert!(fixture.stop().is_empty());
    }
}

#[test]
fn poisoned_data_status_and_diagnostic_locks_are_explicit_not_recovered_guards() {
    for kind in 0..5 {
        let shared = Shared::new(&Wake::new(|_| {}));
        assert!(
            catch_unwind(AssertUnwindSafe(|| match kind {
                0 => {
                    let _guard = shared.index.write().unwrap();
                    panic!("poison owned index data");
                }
                1 => {
                    let _guard = shared.phase.lock().unwrap();
                    panic!("poison owned index status");
                }
                2 => {
                    let _guard = shared.note.lock().unwrap();
                    panic!("poison owned index diagnostics");
                }
                3 => {
                    let _guard = shared.history.lock().unwrap();
                    panic!("poison owned revision history");
                }
                _ => {
                    let _guard = shared.pending_paths.lock().unwrap();
                    panic!("poison owned pending paths");
                }
            }))
            .is_err()
        );
        match kind {
            0 => {
                assert!(shared.read().is_err());
                assert!(shared.try_read().is_err());
                assert!(shared.write().is_err());
                assert!(
                    shared
                        .try_changes_since((0, 0), Path::new(r"C:\owned"))
                        .is_err()
                );
            }
            1 => assert!(
                matches!(shared.phase(), Phase::Failed(error) if error.contains("poisoned"))
            ),
            2 => assert!(shared.note().unwrap().contains("poisoned")),
            3 => {
                assert!(
                    shared
                        .read_changes(None)
                        .err()
                        .unwrap()
                        .contains("revision-history")
                );
                assert!(
                    shared
                        .try_changes_since((0, 0), Path::new(r"C:\owned"))
                        .err()
                        .unwrap()
                        .contains("revision-history")
                );
            }
            _ => assert!(
                shared
                    .mark_dirty("owned".into(), "owned\\file.txt".into())
                    .unwrap_err()
                    .contains("pending-path")
            ),
        }
    }
}

#[test]
fn read_access_does_not_invalidate_content_but_write_close_and_overflow_do() {
    use notify::event::{AccessKind, AccessMode, MetadataKind, ModifyKind};

    let fixture = Fixture::new();
    let path = fixture.root.join("owned.txt");
    fs::write(&path, b"owned").unwrap();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&fixture.root),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let shared = Shared::fixture(built.index);
    for kind in [
        notify::EventKind::Access(AccessKind::Read),
        notify::EventKind::Access(AccessKind::Open(AccessMode::Read)),
        notify::EventKind::Access(AccessKind::Close(AccessMode::Read)),
        notify::EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime)),
    ] {
        worker::handle_watch_event(&shared, Ok(notify::Event::new(kind).add_path(path.clone())));
    }
    worker::apply_dirty(&shared).unwrap();
    let snapshot = shared.read_changes(None).unwrap();
    let revision = snapshot.revision;
    assert!(matches!(snapshot.paths, ChangedPaths::Paths(paths) if paths.is_empty()));
    drop(snapshot.index);
    worker::handle_watch_event(
        &shared,
        Ok(
            notify::Event::new(notify::EventKind::Access(AccessKind::Close(
                AccessMode::Write,
            )))
            .add_path(path.clone()),
        ),
    );
    worker::apply_dirty(&shared).unwrap();
    let snapshot = shared.read_changes(Some(revision)).unwrap();
    assert!(matches!(
        snapshot.paths,
        ChangedPaths::Paths(paths) if paths == HashSet::from([path])
    ));
    let revision = snapshot.revision;
    drop(snapshot.index);
    worker::handle_watch_event(
        &shared,
        Ok(notify::Event::new(notify::EventKind::Any).set_flag(notify::event::Flag::Rescan)),
    );
    worker::apply_dirty(&shared).unwrap();
    assert!(shared.overflow.load(Ordering::Relaxed));
    assert!(matches!(
        shared.read_changes(Some(revision)).unwrap().paths,
        ChangedPaths::All
    ));
}

#[test]
fn change_pressure_coalesces_into_a_full_rebuild_instead_of_unbounded_queues() {
    let shared = Shared::new(&Wake::new(|_| {}));
    *shared.replay.lock().unwrap() = Some(HashSet::new());
    for index in 0..MAX_DIRTY * 2 {
        shared
            .mark_dirty(
                format!("owned-change-{index}").into(),
                format!("owned-change-{index}\\file.txt").into(),
            )
            .unwrap();
    }

    assert!(shared.overflow.load(Ordering::Relaxed));
    assert!(shared.dirty.lock().unwrap().len() <= MAX_DIRTY);
    assert!(shared.replay.lock().unwrap().as_ref().unwrap().len() <= MAX_DIRTY);
}

#[test]
fn callback_panics_stop_the_owner_and_keep_the_original_failure() {
    let shared = Shared::new(&Wake::new(|_| panic!("controlled watcher wake failure")));
    worker::handle_watch_event(&shared, Err(notify::Error::generic("owned watch error")));
    assert!(shared.stopped());
    assert!(matches!(
        shared.phase(),
        Phase::Failed(error) if error.contains("controlled watcher wake failure")
    ));
    assert!(shared.note().unwrap().contains("owned watch error"));
}
