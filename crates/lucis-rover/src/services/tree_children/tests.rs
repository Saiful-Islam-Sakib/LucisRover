use super::*;
use lucis_rover_core::{pane::Pane, path::os_path};
use lucis_rover_ops::step::Step;
use std::{
    fs, io,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TIMEOUT: Duration = Duration::from_secs(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "lucis-rover-navtree-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(os_path(&path)).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(os_path(&self.0)) {
            eprintln!("Couldn't clean tree fixture {}: {error}", self.0.display());
        }
    }
}

#[test]
fn native_parent_does_not_read_its_trimmed_display_alias() {
    let root = Fixture::new();
    let native = root.folder("native. ");
    let alias = root.folder("native");
    let selected = native.join("selected");
    fs::create_dir(os_path(&selected)).unwrap();
    fs::create_dir(alias.join("different")).unwrap();
    assert_eq!(
        subfolders(&native, false, false, &CancelToken::default())
            .unwrap()
            .paths,
        vec![selected]
    );
}

#[test]
fn directory_only_natural_order_retains_requested_parent_paths() {
    let root = Fixture::new();
    let later = root.folder("folder10");
    let earlier = root.folder("folder2");
    fs::File::create_new(root.0.join("file.txt")).unwrap();
    assert_eq!(
        subfolders(&root.0, false, false, &CancelToken::default())
            .unwrap()
            .paths,
        vec![earlier, later]
    );
}

fn listed(paths: Vec<PathBuf>) -> ListResult {
    Ok(Listed {
        paths,
        skipped: None,
    })
}

fn finish(cache: &mut ChildCache, path: &Path) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    while cache.loading(path) {
        notices.extend(cache.poll());
        assert!(
            Instant::now() < deadline,
            "Tree request did not acknowledge exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
    notices
}

#[test]
fn pane_refresh_revalidates_related_children_without_blanking_or_unrelated_io() {
    let root = Fixture::new();
    let parent = root.folder("parent");
    let old_child = parent.join("kept");
    fs::create_dir(&old_child).unwrap();
    let unrelated = root.folder("unrelated");
    let mut pane = Pane::new(|| {});
    pane.navigate(parent.clone());
    let mut listing = PaneListing {
        tab: 1,
        generation: pane.listing_generation(),
        path: parent.clone(),
    };
    let wake = Wake::new(|_| {});
    let mut cache = ChildCache::default();
    assert!(
        cache
            .begin_frame([&listing], false, false, &wake)
            .is_empty()
    );
    for path in [&parent, &unrelated] {
        cache.request(path.clone(), false, false, &wake).unwrap();
        assert!(finish(&mut cache, path).is_empty());
    }
    let new_child = parent.join("created");
    fs::create_dir(&new_child).unwrap();
    fs::create_dir(unrelated.join("not-refreshed")).unwrap();
    assert_eq!(
        cache.children(&parent),
        Some([old_child.clone()].as_slice())
    );
    assert!(cache.children(&unrelated).unwrap().is_empty());
    pane.refresh();
    assert_ne!(pane.listing_generation(), listing.generation);
    listing.generation = pane.listing_generation();
    assert!(
        cache
            .begin_frame([&listing], false, false, &wake)
            .is_empty()
    );
    assert!(cache.loading(&parent));
    assert_eq!(
        cache.children(&parent),
        Some([old_child.clone()].as_slice())
    );
    let generation = cache.slots[&parent].task.as_ref().unwrap().generation();
    assert!(
        cache
            .begin_frame([&listing], false, false, &wake)
            .is_empty()
    );
    assert_eq!(
        cache.slots[&parent].task.as_ref().unwrap().generation(),
        generation
    );
    assert!(finish(&mut cache, &parent).is_empty());
    assert_eq!(
        cache.children(&parent),
        Some([new_child, old_child].as_slice())
    );
    assert!(!cache.loading(&unrelated));
    assert!(cache.children(&unrelated).unwrap().is_empty());
}

#[test]
fn operation_scopes_replace_pending_requests_and_coalesce_with_pane_refresh() {
    for refresh_visible_pane in [false, true] {
        let root = Fixture::new();
        let parent = root.folder("parent");
        let old_child = parent.join("removed");
        fs::create_dir(&old_child).unwrap();
        let unrelated = root.folder("unrelated");
        let mut pane = Pane::new(|| {});
        let current = if refresh_visible_pane {
            &parent
        } else {
            &unrelated
        };
        pane.navigate(current.clone());
        let mut listing = PaneListing {
            tab: 1,
            generation: pane.listing_generation(),
            path: current.clone(),
        };
        let wake = Wake::new(|_| {});
        let mut cache = ChildCache::default();
        assert!(
            cache
                .begin_frame([&listing], false, false, &wake)
                .is_empty()
        );
        for path in [&parent, &unrelated] {
            cache.request(path.clone(), false, false, &wake).unwrap();
            assert!(finish(&mut cache, path).is_empty());
        }
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (queued_tx, queued_rx) = mpsc::channel();
        let owner = thread::current().id();
        let old_wake = Wake::new(move |_| {
            if thread::current().id() != owner {
                queued_tx.send(()).unwrap();
            }
        });
        let cancel = CancelToken::default();
        let control = cancel.clone();
        let obsolete = old_child.clone();
        cache
            .request_using(&parent, || {
                tasks::spawn("navigation-tree", &old_wake, cancel, move || {
                    ready_tx.send(()).unwrap();
                    release_rx.recv_timeout(TIMEOUT).unwrap();
                    listed(vec![obsolete])
                })
            })
            .unwrap();
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        fs::remove_dir(&old_child).unwrap();
        let new_child = parent.join("created");
        fs::create_dir(&new_child).unwrap();
        fs::create_dir(unrelated.join("not-refreshed")).unwrap();
        let changes = Changes::from_steps(&[Step::Delete(old_child.clone())]);
        cache.invalidate_related(&changes);
        cache.invalidate_related(&changes);
        assert!(control.is_cancelled());
        assert_eq!(
            cache.children(&parent),
            Some([old_child.clone()].as_slice())
        );
        if refresh_visible_pane {
            pane.refresh();
            listing.generation = pane.listing_generation();
        }
        assert!(
            cache
                .begin_frame([&listing], false, false, &wake)
                .is_empty()
        );
        assert!(cache.loading(&parent));
        assert_eq!(cache.children(&parent), Some([old_child].as_slice()));
        let generation = cache.slots[&parent].task.as_ref().unwrap().generation();
        assert!(
            cache
                .begin_frame([&listing], false, false, &wake)
                .is_empty()
        );
        assert_eq!(
            cache.slots[&parent].task.as_ref().unwrap().generation(),
            generation
        );
        assert!(finish(&mut cache, &parent).is_empty());
        assert_eq!(
            cache.children(&parent),
            Some([new_child.clone()].as_slice())
        );
        release_tx.send(()).unwrap();
        queued_rx.recv_timeout(TIMEOUT).unwrap();
        assert!(cache.poll().is_empty());
        assert_eq!(cache.children(&parent), Some([new_child].as_slice()));
        assert!(!cache.loading(&unrelated));
        assert!(cache.children(&unrelated).unwrap().is_empty());
    }
}

#[test]
fn queued_refresh_and_new_requests_wait_for_cancelled_workers_to_actually_exit() {
    let root = Fixture::new();
    let mut cache = ChildCache::default();
    let wake = Wake::new(|_| {});
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut releases = Vec::new();
    let mut parents = Vec::new();
    for index in 0..MAX_ACTIVE {
        let parent = root.folder(&format!("parent{index}"));
        cache.request(parent.clone(), false, false, &wake).unwrap();
        assert!(finish(&mut cache, &parent).is_empty());
        let (release_tx, release_rx) = mpsc::channel();
        releases.push(release_tx);
        let ready_tx = ready_tx.clone();
        let release_rx = Mutex::new(release_rx);
        let owner = thread::current().id();
        let blocked_wake = Wake::new(move |_| {
            if thread::current().id() != owner {
                ready_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            }
        });
        cache
            .request_using(&parent, || {
                tasks::spawn(
                    "navigation-tree",
                    &blocked_wake,
                    CancelToken::default(),
                    || listed(Vec::new()),
                )
            })
            .unwrap();
        ready_rx.recv_timeout(TIMEOUT).unwrap();
        parents.push(parent);
    }
    let mut changes = Changes::default();
    changes.include(&root.0);
    cache.invalidate_related(&changes);
    assert!(cache.begin_frame([], false, false, &wake).is_empty());
    assert!(parents.iter().all(|path| {
        cache.loading(path)
            && cache.slots[path].task.is_none()
            && cache.children(path).unwrap().is_empty()
    }));
    releases.remove(0).send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while cache.retired.len() == MAX_ACTIVE {
        assert!(cache.poll().is_empty());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(cache.begin_frame([], false, false, &wake).is_empty());
    assert_eq!(
        cache
            .slots
            .values()
            .filter(|slot| slot.task.is_some())
            .count(),
        1
    );
    cache.invalidate();
    let fresh = root.folder("new-parent");
    let child = fresh.join("created");
    fs::create_dir(&child).unwrap();
    cache.request(fresh.clone(), false, false, &wake).unwrap();
    assert!(cache.loading(&fresh) && cache.slots[&fresh].task.is_none());
    for release in releases {
        release.send(()).unwrap();
    }
    while !cache.retired.is_empty() || cache.loading(&fresh) {
        assert!(cache.poll().is_empty());
        assert!(cache.begin_frame([], false, false, &wake).is_empty());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(cache.children(&fresh), Some([child].as_slice()));
}

#[test]
fn invalidation_cancels_and_discards_late_same_path_results() {
    let parent = PathBuf::from(r"C:\owned-test\navigation");
    let old_child = parent.join("old");
    let new_child = parent.join("new");
    let expected = vec![new_child.clone()];
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (queued_tx, queued_rx) = mpsc::channel();
    let owner = thread::current().id();
    let old_wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            queued_tx.send(()).unwrap();
        }
    });
    let cancel = CancelToken::default();
    let control = cancel.clone();
    let mut cache = ChildCache::default();
    cache
        .request_using(&parent, || {
            tasks::spawn("navigation-tree", &old_wake, cancel, move || {
                ready_tx.send(()).unwrap();
                release_rx.recv_timeout(TIMEOUT).unwrap();
                listed(vec![old_child])
            })
        })
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    cache.invalidate();
    assert!(control.is_cancelled());
    cache
        .request_using(&parent, || {
            tasks::spawn(
                "navigation-tree",
                &Wake::new(|_| {}),
                CancelToken::default(),
                move || listed(vec![new_child]),
            )
        })
        .unwrap();
    assert!(finish(&mut cache, &parent).is_empty());
    assert_eq!(cache.children(&parent), Some(expected.as_slice()));
    release_tx.send(()).unwrap();
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(cache.poll().is_empty());
    assert_eq!(cache.children(&parent), Some(expected.as_slice()));
}

#[test]
fn refresh_waits_for_actual_exit_and_retains_cached_data_on_late_failure() {
    for should_panic in [false, true] {
        let parent = PathBuf::from(r"C:\owned-test\navigation");
        let old_child = parent.join("kept");
        let initial = old_child.clone();
        let new_child = parent.join("new");
        let replacement = new_child.clone();
        let mut cache = ChildCache::default();
        cache
            .request_using(&parent, || {
                tasks::spawn(
                    "navigation-tree",
                    &Wake::new(|_| {}),
                    CancelToken::default(),
                    move || listed(vec![initial]),
                )
            })
            .unwrap();
        assert!(finish(&mut cache, &parent).is_empty());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let first = AtomicBool::new(true);
        let owner = thread::current().id();
        let wake = Wake::new(move |_| {
            if thread::current().id() != owner && first.swap(false, Ordering::AcqRel) {
                entered_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                assert!(!should_panic, "tree completion wake failed");
            }
        });
        cache
            .request_using(&parent, || {
                tasks::spawn(
                    "navigation-tree",
                    &wake,
                    CancelToken::default(),
                    move || listed(vec![replacement]),
                )
            })
            .unwrap();
        entered_rx.recv_timeout(TIMEOUT).unwrap();
        cache
            .request_using(&parent, || panic!("duplicate tree request started"))
            .unwrap();
        assert!(cache.poll().is_empty());
        assert!(cache.loading(&parent));
        assert_eq!(
            cache.children(&parent),
            Some([old_child.clone()].as_slice())
        );
        release_tx.send(()).unwrap();
        let notices = finish(&mut cache, &parent);
        if should_panic {
            assert_eq!(notices.len(), 1);
            assert!(notices[0].contains("tree completion wake failed"));
            assert_eq!(cache.children(&parent), Some([old_child].as_slice()));
            assert!(cache.error(&parent).is_some());
        } else {
            assert!(notices.is_empty());
            assert_eq!(cache.children(&parent), Some([new_child].as_slice()));
            assert!(cache.error(&parent).is_none());
        }
    }
}

#[test]
fn spawn_and_read_failures_are_explicit_and_retry_can_recover() {
    let root = Fixture::new();
    let parent = root.0.join("missing");
    let mut cache = ChildCache::default();
    let error = cache
        .request_using(&parent, || {
            Err(TaskError::Spawn {
                name: "navigation-tree".into(),
                error: io::Error::other("injected spawn failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected spawn failure"));
    assert!(!cache.loading(&parent) && cache.children(&parent).is_none());
    assert!(cache.error(&parent).is_some());
    assert!(cache.poll().is_empty());
    let wake = Wake::new(|_| {});
    cache.request(parent.clone(), false, false, &wake).unwrap();
    let notices = finish(&mut cache, &parent);
    assert_eq!(notices.len(), 1);
    assert!(cache.children(&parent).is_none() && cache.error(&parent).is_some());
    assert!(cache.poll().is_empty());
    fs::create_dir(&parent).unwrap();
    let child = parent.join("child");
    fs::create_dir(&child).unwrap();
    cache.request(parent.clone(), false, false, &wake).unwrap();
    assert!(cache.error(&parent).is_none());
    assert!(finish(&mut cache, &parent).is_empty());
    assert_eq!(cache.children(&parent), Some([child].as_slice()));
    assert!(!cache.loading(&parent));
}

#[test]
fn partial_enumeration_retains_folders_and_reports_one_bounded_diagnostic() {
    let root = Fixture::new();
    let later = root.folder("folder10");
    let earlier = root.folder("folder2");
    fs::File::create_new(root.0.join("file.txt")).unwrap();
    let mut entries: Vec<_> = fs::read_dir(os_path(&root.0)).unwrap().collect();
    entries.insert(
        1,
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "injected enumeration failure",
        )),
    );
    let result =
        collect_subfolders(&root.0, false, false, &CancelToken::default(), entries).unwrap();
    assert_eq!(
        result.skipped.as_ref().unwrap().kind,
        FsErrorKind::PermissionDenied
    );
    let mut cache = ChildCache::default();
    cache
        .request_using(&root.0, || {
            tasks::spawn(
                "navigation-tree",
                &Wake::new(|_| {}),
                CancelToken::default(),
                move || Ok(result),
            )
        })
        .unwrap();
    let notices = finish(&mut cache, &root.0);
    assert_eq!(cache.children(&root.0), Some([earlier, later].as_slice()));
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("Some subfolders"));
    assert!(cache.error(&root.0).is_some());
    assert!(cache.poll().is_empty());
}
