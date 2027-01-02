use super::*;
use std::{
    io::Write,
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize},
    },
    thread,
};

const TIMEOUT: Duration = Duration::from_secs(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "lucis-rover-box-search-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn file(&self, name: &str) -> Entry {
        let path = self.0.join(name);
        fs::File::create_new(&path)
            .unwrap()
            .write_all(b"owned search fixture")
            .unwrap();
        Entry::from_path(&path).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "Couldn't clean search fixture {}: {error}",
                self.0.display()
            );
        }
    }
}

fn snapshot(entry: Entry, partial: bool) -> Found {
    Found {
        entries: vec![entry],
        total: 1,
        elapsed: Duration::ZERO,
        indexed: false,
        note: None,
        partial,
        global_changes: false,
    }
}

fn finish(search: &mut BoxSearch) -> Option<Found> {
    let deadline = Instant::now() + TIMEOUT;
    let mut latest = None;
    while search.busy {
        if let Some(found) = search.poll() {
            latest = Some(found);
        }
        assert!(Instant::now() < deadline, "Search did not acknowledge exit");
        thread::sleep(Duration::from_millis(1));
    }
    latest
}

#[test]
fn nested_excluded_content_changes_request_a_new_authoritative_search() {
    let fixture = Fixture::new();
    let nested = fixture.0.join("target");
    fs::create_dir(&nested).unwrap();
    let path = nested.join("body.txt");
    fs::write(&path, b"unrelated body").unwrap();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&fixture.0),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let names = index_svc::Shared::fixture(built.index);
    let snapshot = names.read_changes(None).unwrap();
    let key = Key {
        text: "content:needle".into(),
        folder: fixture.0.clone(),
        hidden: false,
        protected: false,
        epoch: snapshot.revision.0,
        changes: snapshot.revision.1,
        tags: 0,
        content: (0, 0),
    };
    drop(snapshot.index);
    let mut search = BoxSearch {
        text: key.text.clone(),
        content_terms: vec!["needle".into()],
        sent: Some(key.clone()),
        ..BoxSearch::default()
    };
    let make_job = || ContentJob {
        folder: fixture.0.clone(),
        terms: vec!["needle".into()],
        query: None,
        vis: Visibility::default(),
        limit: 20_000,
        everything: false,
        index: None,
    };
    search.start_content(make_job(), &Wake::new(|_| {}));
    assert!(finish(&mut search).unwrap().entries.is_empty());
    fs::write(&path, b"needle in the excluded descendant").unwrap();
    names.refresh_fixture(&path).unwrap();
    let snapshot = names.read_changes(None).unwrap();
    let mut next = key;
    next.epoch = snapshot.revision.0;
    next.changes = snapshot.revision.1;
    drop(snapshot.index);
    assert!(
        search.should_refresh(&next, Some(&names), None).unwrap(),
        "A final walked result must still observe related nested name-index events"
    );
    search.sent = Some(next);
    search.start_content(make_job(), &Wake::new(|_| {}));
    let found = finish(&mut search).unwrap();
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].path, path);
}

struct Sources {
    names: Arc<index_svc::Shared>,
    content: Arc<content_svc::Shared>,
    store: lucis_rover_content::store::Store,
}

impl Sources {
    fn new(root: &Path) -> Self {
        let index = lucis_rover_index::walk::build(
            &[root.to_path_buf()],
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap()
        .index;
        let names = index_svc::Shared::fixture(index);
        let store = lucis_rover_content::store::Store::open(&root.join("cache")).unwrap();
        let content = content_svc::Shared::fixture_with_names(
            names.clone(),
            store.reader(),
            content_svc::Phase::Ready,
        );
        Self {
            names,
            content,
            store,
        }
    }

    fn publish(&mut self, path: &Path) {
        let document =
            documents::read(path, TextPolicy::Document, &AtomicBool::new(false)).unwrap();
        let text = document.contents.into_text();
        self.store
            .put(
                &path.to_string_lossy(),
                lucis_rover_content::store::Stamp {
                    size: document.metadata.len(),
                    mtime: 1,
                },
                text.as_deref(),
            )
            .unwrap();
        self.content
            .fixture_finish(&mut self.store, &[path])
            .unwrap();
    }

    fn key(&self, folder: &Path) -> Key {
        Key {
            text: "content:needle".into(),
            folder: folder.to_path_buf(),
            hidden: false,
            protected: false,
            epoch: self.names.epoch.load(Ordering::Relaxed),
            changes: self.names.changes.load(Ordering::Relaxed),
            tags: 0,
            content: self.content.revision(),
        }
    }
}

#[test]
fn unrelated_name_and_committed_content_changes_do_not_restart_a_folder_scan() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("shown");
    let other = fixture.0.join("other");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&other).unwrap();
    let selected = folder.join("result.txt");
    let unrelated = other.join("body.txt");
    fs::write(&selected, b"needle in the selected source").unwrap();
    fs::write(&unrelated, b"old unrelated source").unwrap();
    let mut sources = Sources::new(&fixture.0);
    sources.publish(&selected);
    let key = sources.key(&folder);
    let mut search = BoxSearch {
        text: key.text.clone(),
        content_terms: vec!["needle".into()],
        sent: Some(key),
        ..BoxSearch::default()
    };
    search.start_content(
        ContentJob {
            folder: folder.clone(),
            terms: vec!["needle".into()],
            query: None,
            vis: Visibility::default(),
            limit: 20_000,
            everything: false,
            index: Some(sources.content.clone()),
        },
        &Wake::new(|_| {}),
    );
    assert_eq!(finish(&mut search).unwrap().entries[0].path, selected);
    let generation = search.listing_generation();
    fs::write(&unrelated, b"new unrelated source").unwrap();
    sources.names.refresh_fixture(&unrelated).unwrap();
    sources.publish(&unrelated);
    let next = sources.key(&folder);
    assert!(
        !search
            .should_refresh(&next, Some(&sources.names), Some(&sources.content))
            .unwrap()
    );
    assert_eq!(search.listing_generation(), generation);
    assert!(search.sent.as_ref() == Some(&next));
    fs::write(&selected, b"needle in the changed selected source").unwrap();
    sources.names.refresh_fixture(&selected).unwrap();
    sources.publish(&selected);
    assert!(
        search
            .should_refresh(
                &sources.key(&folder),
                Some(&sources.names),
                Some(&sources.content),
            )
            .unwrap()
    );
    sources.store.close().unwrap();
}

#[test]
fn a_searched_hard_link_keeps_external_alias_events_refreshable_without_a_content_cache() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("shown");
    fs::create_dir(&folder).unwrap();
    let outside = fixture.0.join("outside.txt");
    let alias = folder.join("alias.txt");
    fs::write(&outside, b"initial body").unwrap();
    fs::hard_link(&outside, &alias).unwrap();
    let sources = Sources::new(&fixture.0);
    let mut search = BoxSearch {
        text: "content:needle".into(),
        content_terms: vec!["needle".into()],
        sent: Some(sources.key(&folder)),
        ..BoxSearch::default()
    };
    let make_job = || ContentJob {
        folder: folder.clone(),
        terms: vec!["needle".into()],
        query: None,
        vis: Visibility::default(),
        limit: 20_000,
        everything: false,
        index: None,
    };
    search.start_content(make_job(), &Wake::new(|_| {}));
    assert!(finish(&mut search).unwrap().entries.is_empty());
    fs::write(&outside, b"needle through the external hard link").unwrap();
    sources.names.refresh_fixture(&outside).unwrap();
    let next = sources.key(&folder);
    assert!(
        search
            .should_refresh(&next, Some(&sources.names), None)
            .unwrap(),
        "A known file alias must not become stale merely because its other path is outside the root"
    );
    search.sent = Some(next);
    search.start_content(make_job(), &Wake::new(|_| {}));
    assert_eq!(finish(&mut search).unwrap().entries[0].path, alias);
    sources.store.close().unwrap();
}

#[test]
fn relevant_versions_wait_for_actual_exit_without_being_lost_among_unrelated_edits() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("shown");
    fs::create_dir(&folder).unwrap();
    let selected = folder.join("result.txt");
    let other = fixture.0.join("other.txt");
    fs::write(&selected, b"needle in the selected source").unwrap();
    fs::write(&other, b"other source").unwrap();
    let mut sources = Sources::new(&fixture.0);
    sources.publish(&selected);
    let mut search = BoxSearch {
        text: "content:needle".into(),
        content_terms: vec!["needle".into()],
        sent: Some(sources.key(&folder)),
        ..BoxSearch::default()
    };
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let first = AtomicBool::new(true);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && first.swap(false, Ordering::AcqRel) {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    search.start_content(
        ContentJob {
            folder: folder.clone(),
            terms: vec!["needle".into()],
            query: None,
            vis: Visibility::default(),
            limit: 20_000,
            everything: false,
            index: Some(sources.content.clone()),
        },
        &wake,
    );
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let generation = search.listing_generation();
    sources.names.refresh_fixture(&selected).unwrap();
    let mut next = sources.key(&folder);
    let mut cancelled = false;
    for _ in 0..3 {
        cancelled |= search
            .should_refresh(&next, Some(&sources.names), Some(&sources.content))
            .unwrap();
        sources.names.refresh_fixture(&other).unwrap();
        next = sources.key(&folder);
    }
    let unchanged = search.busy && generation == search.listing_generation();
    release_tx.send(()).unwrap();
    finish(&mut search);
    assert!(!cancelled && unchanged);
    assert!(
        search
            .should_refresh(&next, Some(&sources.names), Some(&sources.content))
            .unwrap()
    );
    let mut visible = next.clone();
    visible.hidden = true;
    assert!(search.should_refresh(&visible, None, None).unwrap());
    search.invalidate();
    assert!(search.should_refresh(&next, None, None).unwrap());
    sources.store.close().unwrap();
}

#[test]
fn temporarily_busy_tracking_retries_and_failed_tracking_reports_once_without_starvation() {
    let fixture = Fixture::new();
    let entry = fixture.file("result.txt");
    let key = Key {
        text: "content:owned".into(),
        folder: fixture.0.clone(),
        hidden: false,
        protected: false,
        epoch: 1,
        changes: 0,
        tags: 0,
        content: (0, 0),
    };
    let mut search = BoxSearch {
        text: key.text.clone(),
        content_terms: vec!["owned".into()],
        sent: Some(key.clone()),
        ..BoxSearch::default()
    };
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    search.start("content-search", &Wake::new(|_| {}), move |_, report| {
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        report(snapshot(entry, false));
    });
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let mut next = key.clone();
    next.changes = 1;
    let deferred = !search.should_refresh_using(&next, |_, _| Ok(None)).unwrap();
    let unacknowledged = search.sent.as_ref() == Some(&key);
    let error = search
        .should_refresh_using(&next, |_, _| Err("owned scope-tracking failure".into()))
        .unwrap_err();
    next.changes += 1;
    let pending = !search
        .should_refresh_using(&next, |_, _| panic!("A pending refresh re-read its scopes"))
        .unwrap();
    release_tx.send(()).unwrap();
    finish(&mut search);
    assert!(deferred && unacknowledged && pending);
    assert_eq!(error, "owned scope-tracking failure");
    assert!(
        search
            .should_refresh_using(&next, |_, _| panic!("The accepted retry lost its scopes"))
            .unwrap()
    );
}

#[test]
fn invalidation_rejects_old_results_without_clearing_the_query_or_saved_label() {
    let root = Fixture::new();
    let old = root.file("old.txt");
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (cancelled_tx, cancelled_rx) = mpsc::channel();
    let mut search = BoxSearch {
        text: "*.txt".into(),
        label: Some("Text files".into()),
        sent: Some(Key {
            text: "*.txt".into(),
            folder: root.0.clone(),
            hidden: false,
            protected: false,
            epoch: 1,
            changes: 1,
            tags: 1,
            content: (1, 1),
        }),
        ..BoxSearch::default()
    };
    search.start("tag-search", &Wake::new(|_| {}), move |cancel, report| {
        report(snapshot(old, false));
        ready_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        cancelled_tx.send(cancel.load(Ordering::Acquire)).unwrap();
    });
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    search.invalidate();
    release_tx.send(()).unwrap();
    assert!(cancelled_rx.recv_timeout(TIMEOUT).unwrap());
    assert!(search.poll().is_none());
    assert!(!search.busy && search.sent.is_none());
    assert_eq!(search.text, "*.txt");
    assert_eq!(search.label.as_deref(), Some("Text files"));
    assert!(
        search
            .edited
            .is_some_and(|edited| edited.elapsed() >= DEBOUNCE)
    );
}

#[test]
fn result_refresh_retains_query_selection_and_completed_listing_revision() {
    use crate::services::listing_changes::{ListingRevisions, PaneListing};
    use lucis_rover_core::pane::LoadState;

    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + TIMEOUT;
        while pane.is_listing() {
            assert!(Instant::now() < deadline, "Listing did not finish");
            pane.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(pane.state(), LoadState::Ready { .. }));
    }
    let root = Fixture::new();
    let entry = root.file("result.txt");
    let path = entry.path.clone();
    let mut pane = Pane::new(|| {});
    pane.navigate(root.0.clone());
    wait(&mut pane);
    pane.click(0, false, false);
    let mut search = BoxSearch {
        text: "content:owned".into(),
        label: Some("Owned notes".into()),
        sent: Some(Key {
            text: "content:owned".into(),
            folder: root.0.clone(),
            hidden: false,
            protected: false,
            epoch: 0,
            changes: 0,
            tags: 0,
            content: (0, 0),
        }),
        ..BoxSearch::default()
    };
    let wake = Wake::new(|_| {});
    search.start("content-search", &wake, move |_, report| {
        report(snapshot(entry, false));
    });
    let found = finish(&mut search).unwrap();
    pane.show_results(found.entries, found.elapsed);
    assert_eq!(pane.listing_generation(), 0);
    let mut listing = PaneListing {
        tab: 1,
        generation: search.listing_generation(),
        path: root.0.clone(),
    };
    let mut revisions = ListingRevisions::default();
    assert!(revisions.update([&listing]).affects(&path));
    fs::write(&path, b"owned changed matching line").unwrap();
    search.refresh(&mut pane);
    assert!(search.sent.is_none() && pane.is_results());
    assert_eq!(search.text, "content:owned");
    assert_eq!(search.label.as_deref(), Some("Owned notes"));
    let current = path.clone();
    search.start("content-search", &wake, move |_, report| {
        report(snapshot(Entry::from_path(&current).unwrap(), false));
    });
    listing.generation = search.listing_generation();
    let changed = revisions.update([&listing]);
    assert!(changed.affects(&path));
    assert!(!changed.affects(&root.0.with_extension("unrelated")));
    let found = finish(&mut search).unwrap();
    pane.show_results(found.entries, found.elapsed);
    assert_eq!(pane.cursor_entry().unwrap().size, Some(27));
    assert_eq!(pane.selected_entries().next().unwrap().path, path);
    listing.generation = search.listing_generation();
    assert!(!revisions.update([&listing]).affects(&path));

    search.clear();
    pane.end_results();
    wait(&mut pane);
    let previous = pane.listing_generation();
    fs::write(&path, b"owned").unwrap();
    search.refresh(&mut pane);
    assert_ne!(pane.listing_generation(), previous);
    wait(&mut pane);
    assert_eq!(pane.cursor_entry().unwrap().size, Some(5));
    assert_eq!(pane.selected_entries().next().unwrap().path, path);
}

#[test]
fn replacement_cancels_and_discards_late_snapshots() {
    let root = Fixture::new();
    let old = root.file("old.txt");
    let new = root.file("new.txt");
    let expected = new.path.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (cancelled_tx, cancelled_rx) = mpsc::channel();
    let wake = Wake::new(|_| {});
    let mut search = BoxSearch::default();
    search.start("box-search", &wake, move |cancel, report| {
        ready_tx.send(()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        cancelled_tx.send(cancel.load(Ordering::Acquire)).unwrap();
        report(snapshot(old, false));
    });
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    search.start("box-search", &wake, move |_, report| {
        report(snapshot(new, false));
    });
    release_tx.send(()).unwrap();
    assert!(cancelled_rx.recv_timeout(TIMEOUT).unwrap());
    let found = finish(&mut search).unwrap();
    assert_eq!(found.entries[0].path, expected);
    assert!(search.status.as_ref().unwrap().error.is_none());
}

#[test]
fn final_snapshot_does_not_finish_before_worker_exit() {
    let root = Fixture::new();
    let entry = root.file("result.txt");
    let expected = entry.path.clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let first = AtomicBool::new(true);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && first.swap(false, Ordering::AcqRel) {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let mut search = BoxSearch::default();
    search.start("content-search", &wake, move |_, report| {
        report(snapshot(entry, false));
    });
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let found = search.poll().unwrap();
    assert_eq!(found.entries[0].path, expected);
    assert!(search.busy, "A final snapshot is not proof of actual exit");
    release_tx.send(()).unwrap();
    finish(&mut search);
    assert!(search.status.as_ref().unwrap().error.is_none());
    assert!(search.request.is_none());
}

#[test]
fn late_failure_keeps_final_snapshot_and_reports_error() {
    let root = Fixture::new();
    let entry = root.file("result.txt");
    let expected = entry.path.clone();
    let owner = thread::current().id();
    let calls = AtomicUsize::new(0);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && calls.fetch_add(1, Ordering::Relaxed) == 1 {
            panic!("late search wake");
        }
    });
    let mut search = BoxSearch::default();
    search.start("box-search", &wake, move |_, report| {
        report(snapshot(entry, false));
    });
    let found = finish(&mut search).unwrap();
    assert_eq!(found.entries[0].path, expected);
    let status = search.status.as_ref().unwrap();
    assert_eq!(status.count, 1);
    assert!(status.error.as_ref().unwrap().contains("late search wake"));
    assert!(!search.busy && search.request.is_none());
}

#[test]
fn domain_failures_preserve_partial_results_without_claiming_successful_completion() {
    let root = Fixture::new();
    let entry = root.file("partial.txt");
    let expected = entry.path.clone();
    let missing = root.0.join("missing-index-input");
    let mut search = BoxSearch::default();
    search.start_fallible("box-search", &Wake::new(|_| {}), move |_, report| {
        report(snapshot(entry, true));
        fs::read(&missing).map_err(|error| format!("Name index read failed: {error}"))?;
        Ok(())
    });
    let found = finish(&mut search).unwrap();
    assert_eq!(found.entries[0].path, expected);
    let status = search.status.as_ref().unwrap();
    assert_eq!(status.count, 1);
    assert!(
        status
            .error
            .as_ref()
            .unwrap()
            .contains("Name index read failed")
    );
    assert!(!search.busy);
}

#[test]
fn missing_final_snapshot_and_worker_panics_are_explicit() {
    let root = Fixture::new();
    let entry = root.file("partial.txt");
    for (report_partial, should_panic) in [(false, false), (true, false), (true, true)] {
        let entry = entry.clone();
        let mut search = BoxSearch::default();
        search.start("box-search", &Wake::new(|_| {}), move |_, report| {
            if report_partial {
                report(snapshot(entry, true));
            }
            assert!(!should_panic, "search work failed");
        });
        assert_eq!(finish(&mut search).is_some(), report_partial);
        assert_eq!(
            search.status.as_ref().unwrap().count,
            usize::from(report_partial)
        );
        let error = search.status.as_ref().unwrap().error.as_ref().unwrap();
        assert!(error.contains("box-search"));
        assert!(error.contains(if should_panic {
            "search work failed"
        } else {
            "stopped without a result"
        }));
        assert!(!search.busy && search.request.is_none());
    }
}

#[test]
fn groups_thousands() {
    assert_eq!(thousands(999), "999");
    assert_eq!(thousands(1_234_567), "1,234,567");
}

fn indexed_job(
    phase: crate::content_svc::Phase,
) -> (Fixture, lucis_rover_content::store::Store, ContentJob) {
    use lucis_rover_content::store::{Stamp, Store};

    let fixture = Fixture::new();
    let folder = fixture.0.join("source");
    fs::create_dir(&folder).unwrap();
    let entry = fixture.file(r"source\result.txt");
    let names = lucis_rover_index::walk::build(
        std::slice::from_ref(&folder),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap()
    .index;
    let mut store = Store::open(&fixture.0.join("cache")).unwrap();
    store
        .put(
            &entry.path.to_string_lossy(),
            Stamp {
                size: entry.size.unwrap(),
                mtime: 0,
            },
            Some("needle in cached text"),
        )
        .unwrap();
    store.commit().unwrap();
    let index = crate::content_svc::Shared::fixture(names, store.reader(), phase);
    let job = ContentJob {
        folder,
        terms: vec!["needle".into()],
        query: None,
        vis: Visibility {
            hidden: false,
            protected: false,
        },
        limit: 20_000,
        everything: false,
        index: Some(index),
    };
    (fixture, store, job)
}

#[test]
fn an_unavailable_content_index_still_reads_the_requested_files() {
    let (_fixture, store, job) = indexed_job(crate::content_svc::Phase::Failed(
        "owned content-index read failure".into(),
    ));
    let path = job.folder.join("result.txt");
    fs::write(&path, b"needle in readable source").unwrap();
    let mut last = None;
    let result = job.run(&AtomicBool::new(false), |found| last = Some(found));
    assert!(result.is_ok(), "{result:?}");
    let found = last.unwrap();
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].path, path);
    assert!(!found.partial && !found.indexed);
    assert!(
        found
            .note
            .unwrap()
            .contains("owned content-index read failure")
    );
    store.close().unwrap();
}

#[test]
fn ready_cached_content_hits_are_verified_before_becoming_visible() {
    let (_fixture, store, job) = indexed_job(crate::content_svc::Phase::Ready);
    let mut snapshots = Vec::new();
    job.run(&AtomicBool::new(false), |found| snapshots.push(found))
        .unwrap();
    assert!(!snapshots.last().unwrap().partial);
    assert!(
        snapshots.iter().all(|found| found.entries.is_empty()),
        "A cached body that no longer matches must not become a visible result"
    );
    store.close().unwrap();
}

#[test]
fn partial_cached_hits_do_not_survive_the_final_folder_walk_union() {
    let (_fixture, store, job) = indexed_job(crate::content_svc::Phase::Indexing);
    let path = job.folder.join("fresh.txt");
    fs::write(&path, b"needle in fresh source").unwrap();
    let mut last = None;
    job.run(&AtomicBool::new(false), |found| last = Some(found))
        .unwrap();
    let found = last.unwrap();
    assert!(!found.partial && !found.indexed);
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].path, path);
    store.close().unwrap();
}

#[test]
fn refreshing_content_keeps_selection_until_authoritative_results_replace_candidates() {
    let (_fixture, store, job) = indexed_job(crate::content_svc::Phase::Ready);
    fs::write(job.folder.join("result.txt"), b"needle in the indexed file").unwrap();
    let selected = job.folder.join("fresh.txt");
    fs::write(&selected, b"needle outside the cached snapshot").unwrap();
    let key = Key {
        text: "content:needle".into(),
        folder: job.folder.clone(),
        hidden: false,
        protected: false,
        epoch: 0,
        changes: 0,
        tags: 0,
        content: (0, 0),
    };
    let mut search = BoxSearch {
        text: key.text.clone(),
        sent: Some(key.clone()),
        ..BoxSearch::default()
    };
    let first = ContentJob {
        folder: job.folder.clone(),
        terms: job.terms.clone(),
        query: None,
        vis: job.vis,
        limit: 20_000,
        everything: false,
        index: job.index.clone(),
    };
    search.start_content(first, &Wake::new(|_| {}));
    let found = finish(&mut search).unwrap();
    let mut pane = Pane::new(|| {});
    pane.show_results(found.entries, found.elapsed);
    let row = (0..pane.len())
        .find(|&row| pane.entry(row).path == selected)
        .unwrap();
    pane.click(row, false, false);

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let first = AtomicBool::new(true);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner && first.swap(false, Ordering::AcqRel) {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    search.refresh(&mut pane);
    search.sent = Some(key);
    search.start_content(job, &wake);
    entered_rx.recv_timeout(TIMEOUT).unwrap();
    let found = search.poll().unwrap();
    let partial = found.partial;
    let mut latest = search.sent.clone().unwrap();
    latest.changes += 1;
    latest.content.1 += 1;
    let deferred = search.defer_version_change(&latest);
    let mut edited = latest.clone();
    edited.text.push_str(" edited");
    let defers_edit = search.defer_version_change(&edited);
    pane.show_results(found.entries, found.elapsed);
    let current = pane
        .selected_entries()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    release_tx.send(()).unwrap();
    finish(&mut search);
    assert!(
        !partial,
        "An incomplete refresh must not displace the current selection"
    );
    assert_eq!(current, [selected]);
    assert!(deferred && !defers_edit);
    assert!(!search.defer_version_change(&latest));
    store.close().unwrap();
}

#[test]
fn content_walk_preserves_readable_results_and_reports_corrupt_sources() {
    let root = Fixture::new();
    let readable = root.file("readable.txt");
    root.file("broken.docx");
    let job = ContentJob {
        folder: root.0.clone(),
        terms: vec!["owned".into()],
        query: None,
        vis: Visibility {
            hidden: false,
            protected: false,
        },
        limit: 20_000,
        everything: false,
        index: None,
    };
    let mut last = None;
    let error = job
        .run(&AtomicBool::new(false), |found| last = Some(found))
        .expect_err("A corrupt document must not become a successful complete search");
    assert!(error.contains("broken.docx"), "{error}");
    let found = last.unwrap();
    assert!(!found.partial && !found.indexed);
    assert_eq!(found.entries.len(), 1);
    assert_eq!(found.entries[0].path, readable.path);
}

#[test]
fn walk_finds_matches_below_the_folder() {
    let root = Fixture::new();
    fs::create_dir_all(root.0.join("a").join("b")).unwrap();
    root.file("top.txt");
    root.file(r"a\b\deep.txt");
    root.file(r"a\skip.md");
    let q = Query::parse("*.txt").unwrap();
    let vis = Visibility {
        hidden: false,
        protected: false,
    };
    let mut last = None;
    walk(
        &root.0,
        &q,
        vis,
        20_000,
        &AtomicBool::new(false),
        Instant::now(),
        |f| last = Some(f),
    );
    let f = last.unwrap();
    assert!(!f.partial);
    let mut names: Vec<_> = f.entries.iter().map(|e| e.display_name.clone()).collect();
    names.sort();
    assert_eq!(names, ["deep.txt", "top.txt"]);
}

#[cfg(windows)]
fn native_search_tree() -> (Fixture, PathBuf, Vec<PathBuf>) {
    use lucis_rover_core::path::os_path;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let fixture = Fixture::new();
    let root = fixture.0.join("selected. ");
    let alias = fixture.0.join("selected");
    fs::create_dir(os_path(&root)).unwrap();
    fs::create_dir(&alias).unwrap();
    fs::write(
        alias.join("outside.txt"),
        b"needle outside the selected root",
    )
    .unwrap();
    let mut paths = Vec::new();
    for (index, unit) in [0xd800, 0xd801, 0xfffd].into_iter().enumerate() {
        let name = OsString::from_wide(&[unit, b'.' as u16, b't' as u16, b'x' as u16, b't' as u16]);
        let path = root.join(name);
        fs::write(
            os_path(&path),
            format!("needle owned native source {index}"),
        )
        .unwrap();
        paths.push(path);
    }
    let nested = root.join("nested. ");
    fs::create_dir(os_path(&nested)).unwrap();
    let deep = nested.join("deep.txt");
    fs::write(os_path(&deep), b"needle owned nested source").unwrap();
    paths.push(deep);
    (fixture, root, paths)
}

#[cfg(windows)]
#[test]
fn native_toolbar_name_walk_stays_in_the_selected_literal_tree() {
    let (fixture, root, mut expected) = native_search_tree();
    let mut last = None;
    walk(
        &root,
        &Query::parse("*.txt").unwrap(),
        Visibility::default(),
        20_000,
        &AtomicBool::new(false),
        Instant::now(),
        |found| last = Some(found),
    );
    let found = last.unwrap();
    assert!(!found.partial && !found.indexed);
    assert_eq!(found.total, expected.len());
    let mut actual = found
        .entries
        .into_iter()
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
    let cleanup = fixture.0.clone();
    drop(fixture);
    assert!(!cleanup.exists(), "native fixture cleanup failed");
}

#[cfg(windows)]
#[test]
fn native_toolbar_content_walk_keeps_distinct_native_results() {
    let (fixture, root, mut expected) = native_search_tree();
    let job = ContentJob {
        folder: root,
        terms: vec!["needle".into()],
        query: None,
        vis: Visibility::default(),
        limit: 20_000,
        everything: false,
        index: None,
    };
    let mut last = None;
    job.run(&AtomicBool::new(false), |found| last = Some(found))
        .unwrap();
    let found = last.unwrap();
    assert!(!found.partial && !found.indexed);
    assert_eq!(found.total, expected.len());
    let mut actual = found
        .entries
        .into_iter()
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
    let cleanup = fixture.0.clone();
    drop(fixture);
    assert!(!cleanup.exists(), "native fixture cleanup failed");
}

#[test]
fn search_in_files_results_stay_until_the_tab_leaves_them_or_the_box_is_used() {
    let root = Fixture::new();
    let hit = root.file("hit.txt");
    let other = root.0.join("other");
    fs::create_dir(&other).unwrap();
    let show = |pane: &mut Pane, search: &mut BoxSearch| {
        pane.navigate(root.0.clone());
        pane.show_results(vec![hit.clone()], Duration::ZERO);
        *search = BoxSearch {
            label: Some("Search in files: hit".into()),
            files: Some(root.0.clone()),
            ..BoxSearch::default()
        };
    };
    let mut pane = Pane::new(|| {});
    let mut search = BoxSearch::default();
    assert!(!search.hold_files(&mut pane), "no results to hold");

    show(&mut pane, &mut search);
    assert!(search.hold_files(&mut pane) && pane.is_results());
    assert!(search.files.is_some() && search.label.is_some());

    // Opening another folder ends them.
    pane.navigate(other.clone());
    assert!(search.hold_files(&mut pane));
    assert!(!pane.is_results() && search.files.is_none() && search.label.is_none());

    // Typing in the box hands the tab to the box's own search.
    show(&mut pane, &mut search);
    search.text = "notes".into();
    assert!(!search.hold_files(&mut pane));
    assert!(search.files.is_none() && search.label.is_none() && pane.is_results());
}

#[test]
fn indexed_name_results_refresh_only_for_changes_inside_the_searched_folder() {
    let fixture = Fixture::new();
    let searched = fixture.0.join("searched");
    let elsewhere = fixture.0.join("elsewhere");
    fs::create_dir(&searched).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&fixture.0),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let names = index_svc::Shared::fixture(built.index);
    let key = |names: &index_svc::Shared| {
        let snapshot = names.read_changes(None).unwrap();
        Key {
            text: "*.txt".into(),
            folder: searched.clone(),
            hidden: false,
            protected: false,
            epoch: snapshot.revision.0,
            changes: snapshot.revision.1,
            tags: 0,
            content: (0, 0),
        }
    };
    let mut search = BoxSearch {
        text: "*.txt".into(),
        sent: Some(key(&names)),
        status: Some(Status {
            count: 0,
            total: 0,
            elapsed: Duration::ZERO,
            indexed: true,
            error: None,
            note: None,
        }),
        ..BoxSearch::default()
    };

    // A file changing elsewhere on the drive leaves the results alone.
    let other = elsewhere.join("other.txt");
    fs::write(&other, b"x").unwrap();
    names.refresh_fixture(&other).unwrap();
    let next = key(&names);
    assert!(!search.should_refresh(&next, Some(&names), None).unwrap());
    assert!(
        search.sent.as_ref() == Some(&next),
        "the change is acknowledged"
    );

    // One inside the searched folder refreshes them.
    let inside = searched.join("inside.txt");
    fs::write(&inside, b"x").unwrap();
    names.refresh_fixture(&inside).unwrap();
    assert!(
        search
            .should_refresh(&key(&names), Some(&names), None)
            .unwrap()
    );
}

#[test]
fn indexed_name_results_update_in_place_and_fall_back_when_unsure() {
    let fixture = Fixture::new();
    let searched = fixture.0.join("searched");
    fs::create_dir(&searched).unwrap();
    let a = searched.join("a.txt");
    fs::write(&a, b"x").unwrap();
    let built = lucis_rover_index::walk::build(
        std::slice::from_ref(&fixture.0),
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let names = index_svc::Shared::fixture(built.index);
    let key = |names: &index_svc::Shared| {
        let snapshot = names.read_changes(None).unwrap();
        Key {
            text: "*.txt".into(),
            folder: searched.clone(),
            hidden: false,
            protected: false,
            epoch: snapshot.revision.0,
            changes: snapshot.revision.1,
            tags: 0,
            content: (0, 0),
        }
    };
    let status = |count| Status {
        count,
        total: count,
        elapsed: Duration::ZERO,
        indexed: true,
        error: None,
        note: None,
    };
    let mut pane = Pane::new(|| {});
    pane.show_results(vec![Entry::from_path(&a).unwrap()], Duration::ZERO);
    let mut search = BoxSearch {
        text: "*.txt".into(),
        sent: Some(key(&names)),
        status: Some(status(1)),
        ..BoxSearch::default()
    };
    let shown = |pane: &Pane| {
        let mut names: Vec<_> = pane
            .all_entries()
            .iter()
            .map(|e| e.name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let change = |path: &Path, search: &mut BoxSearch, pane: &mut Pane| {
        names.refresh_fixture(path).unwrap();
        search.patch(&key(&names), &names, pane, 0).unwrap()
    };

    let b = searched.join("b.txt");
    fs::write(&b, b"x").unwrap();
    assert_eq!(
        change(&b, &mut search, &mut pane),
        Some(true),
        "a new match"
    );
    assert_eq!(shown(&pane), ["a.txt", "b.txt"]);
    assert_eq!(search.status.as_ref().unwrap().count, 2);

    let other = searched.join("c.md");
    fs::write(&other, b"x").unwrap();
    assert_eq!(
        change(&other, &mut search, &mut pane),
        Some(true),
        "no match"
    );
    assert_eq!(shown(&pane), ["a.txt", "b.txt"]);

    fs::remove_file(&a).unwrap();
    assert_eq!(
        change(&a, &mut search, &mut pane),
        Some(true),
        "a deleted match"
    );
    assert_eq!(shown(&pane), ["b.txt"]);

    let renamed = searched.join("b.md");
    fs::rename(&b, &renamed).unwrap();
    names.refresh_fixture(&b).unwrap();
    assert_eq!(
        change(&renamed, &mut search, &mut pane),
        Some(true),
        "no longer a match"
    );
    assert!(shown(&pane).is_empty());
    assert!(
        search.sent.as_ref() == Some(&key(&names)),
        "the changes are acknowledged"
    );

    let sub = searched.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("x.txt"), b"x").unwrap();
    assert_eq!(
        change(&sub, &mut search, &mut pane),
        Some(true),
        "a new folder brings its matches"
    );
    assert_eq!(shown(&pane), ["x.txt"]);

    let y = sub.join("y.txt");
    fs::write(&y, b"x").unwrap();
    names.refresh_fixture(&y).unwrap();
    assert_eq!(
        change(&sub, &mut search, &mut pane),
        Some(true),
        "a new file and its folder, as Windows reports them"
    );
    assert_eq!(shown(&pane), ["x.txt", "y.txt"]);

    let moved = searched.join("moved");
    fs::rename(&sub, &moved).unwrap();
    names.refresh_fixture(&sub).unwrap();
    assert_eq!(
        change(&moved, &mut search, &mut pane),
        Some(true),
        "a renamed folder"
    );
    assert_eq!(shown(&pane), ["x.txt", "y.txt"]);
    assert!(
        pane.all_entries()
            .iter()
            .all(|e| e.path.starts_with(&moved)),
        "its results follow the new name"
    );

    let e = searched.join("e.txt");
    fs::write(&e, b"x").unwrap();
    names.refresh_fixture(&e).unwrap();
    assert_eq!(
        search.patch(&key(&names), &names, &mut pane, 2).unwrap(),
        Some(false),
        "more matches than the result limit"
    );
    assert_eq!(shown(&pane), ["x.txt", "y.txt"], "left for the new search");

    search.sent = Some(key(&names));
    search.status = Some(Status {
        total: 5,
        ..status(0)
    });
    let d = searched.join("d.txt");
    fs::write(&d, b"x").unwrap();
    assert_eq!(
        change(&d, &mut search, &mut pane),
        Some(false),
        "cut-off results"
    );
}

#[test]
fn the_folder_watcher_leaves_index_results_to_the_index() {
    let fixture = Fixture::new();
    let entry = fixture.file("result.txt");
    let key = Key {
        text: "result".into(),
        folder: fixture.0.clone(),
        hidden: false,
        protected: false,
        epoch: 1,
        changes: 1,
        tags: 0,
        content: (0, 0),
    };
    let status = |indexed| Status {
        count: 1,
        total: 1,
        elapsed: Duration::ZERO,
        indexed,
        error: None,
        note: None,
    };
    let mut pane = Pane::new(|| {});
    pane.show_results(vec![entry], Duration::ZERO);
    let mut search = BoxSearch {
        text: "result".into(),
        sent: Some(key.clone()),
        status: Some(status(true)),
        ..BoxSearch::default()
    };
    search.folder_changed(&mut pane);
    assert!(
        search.sent.is_some(),
        "index results stay as the index left them"
    );
    search.status = Some(status(false));
    search.folder_changed(&mut pane);
    assert!(search.sent.is_none(), "scanned results search again");
    search.sent = Some(key);
    search.status = Some(status(true));
    search.refresh(&mut pane);
    assert!(search.sent.is_none(), "Refresh still searches again");
}

#[test]
fn a_background_refresh_shows_its_busy_state_only_after_a_moment() {
    let fixture = Fixture::new();
    let entry = fixture.file("result.txt");
    let mut search = BoxSearch::default();
    assert_eq!(search.busy_after(), None);
    let (release_tx, release_rx) = mpsc::channel::<()>();
    search.quiet = true;
    search.start("box-search", &Wake::new(|_| {}), move |_, report| {
        release_rx.recv_timeout(TIMEOUT).ok();
        report(snapshot(entry, false));
    });
    let wait = search.busy_after().unwrap();
    assert!(wait > Duration::ZERO && wait <= QUIET_DELAY);
    search.quiet = false;
    assert_eq!(
        search.busy_after(),
        Some(Duration::ZERO),
        "a typed search shows at once"
    );
    release_tx.send(()).unwrap();
    finish(&mut search);
    assert_eq!(search.busy_after(), None);
}
