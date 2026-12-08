use super::*;
use std::{
    fs,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

const TIMEOUT: Duration = Duration::from_secs(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-folder-tip-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned folder-tip fixture cleanup failed: {error}");
        }
    }
}

fn finish(model: &mut FolderTips) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(model.begin_frame());
        if !model.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Folder-tip worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn cache_eviction_and_replacement_cannot_repopulate_cleared_or_cancelled_keys() {
    let mut model = FolderTips::default();
    for index in 0..MAX_CACHED {
        model
            .cache
            .insert(format!("cached-{index}").into(), Some("old cache".into()));
    }
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let old = Path::new("obsolete");
    model
        .request_using(old, &wake, |_| Ok("obsolete summary".into()))
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(model.cache.len(), 1);
    assert!(model.get(Path::new("cached-0")).is_none());
    let current = Path::new("current");
    model
        .request_using(
            current,
            &Wake::new(|_| {}),
            |_| Ok("current summary".into()),
        )
        .unwrap();
    assert!(model.begin_frame().is_empty());
    assert!(model.get(old).is_none());
    assert_eq!(model.get(current), Some(None));
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.get(current), Some(Some("current summary")));
    assert!(model.get(old).is_none());
    assert_eq!(model.cache.len(), 1);
}

#[test]
fn leaving_a_hover_cancels_pending_work_but_retains_exit_and_late_error_ownership() {
    let mut model = FolderTips::default();
    let path = Path::new("hovered");
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (token_tx, token_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("retired folder-tip wake failed");
        }
    });
    model
        .request_using(path, &wake, move |cancel| {
            token_tx.send(cancel.clone()).unwrap();
            Ok("old hover".into())
        })
        .unwrap();
    let cancel = token_rx.recv_timeout(TIMEOUT).unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(model.begin_frame().is_empty());
    model.end_frame();
    assert!(cancel.is_cancelled() && model.query.is_busy());
    assert!(model.get(path).is_none());
    let wake = Wake::new(|_| {});
    model
        .request_using(path, &wake, |_| Ok("resumed hover".into()))
        .unwrap();
    assert!(model.begin_frame().is_empty());
    assert_eq!(model.get(path), Some(None));
    release_tx.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired folder-tip wake failed"));
    assert_eq!(model.get(path), Some(Some("resumed hover")));
    model
        .request_using(path, &wake, |_| panic!("Cached work restarted"))
        .unwrap();
    assert!(!model.query.is_busy());
}

#[test]
fn task_failures_finish_the_hover_with_an_explicit_cached_error_not_a_spinner_or_retry_loop() {
    let mut model = FolderTips::default();
    let path = Path::new("failed");
    let wake = Wake::new(|_| {});
    model
        .request_using(path, &wake, |_| panic!("controlled folder-tip failure"))
        .unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    let error = model.get(path).flatten().unwrap();
    assert!(error.contains("folder-tip") && error.contains("controlled folder-tip failure"));
    model
        .request_using(path, &wake, |_| panic!("Automatic retry"))
        .unwrap();
    assert!(!model.query.is_busy());
}

#[test]
fn summaries_include_nested_bytes_but_only_top_level_sorted_names() {
    let fixture = Fixture::new();
    let nested = fixture.0.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(fixture.0.join("alpha.txt"), b"0123456789").unwrap();
    fs::write(fixture.0.join("beta.txt"), vec![b'x'; 30]).unwrap();
    fs::write(nested.join("tail.txt"), b"12345").unwrap();
    let summary = scan::summarize(&fixture.0, &CancelToken::default()).unwrap();
    assert_eq!(
        summary,
        "Size: 45 B\nFolders: nested\nFiles: alpha.txt, beta.txt"
    );
}

#[test]
fn limits_cancellation_and_read_errors_cannot_claim_an_unread_folder_is_empty() {
    let fixture = Fixture::new();
    let cancel = CancelToken::default();
    assert_eq!(
        scan::summarize(&fixture.0, &cancel).unwrap(),
        "Empty folder"
    );
    fs::write(fixture.0.join("file"), b"contents").unwrap();
    for (items, time) in [(0, TIMEOUT), (50_000, Duration::ZERO)] {
        let summary = scan::summarize_limited(&fixture.0, &cancel, items, time).unwrap();
        assert!(summary.starts_with("Size: at least ") && summary.contains("Incomplete:"));
        assert!(!summary.contains("Empty folder"));
    }
    let missing = fixture.0.join("missing");
    assert!(
        scan::summarize(&missing, &cancel)
            .unwrap_err()
            .contains("Couldn't read")
    );
    cancel.cancel();
    assert!(
        scan::summarize(&fixture.0, &cancel)
            .unwrap_err()
            .contains("cancelled")
    );
}

#[cfg(windows)]
#[test]
fn summaries_read_the_native_parent_instead_of_its_trimmed_display_alias() {
    use lucis_rover_ops::osfs;
    let fixture = Fixture::new();
    let alias = fixture.0.join("native");
    let native = fixture.0.join("native. ");
    osfs::create_dir(&alias).unwrap();
    osfs::create_dir(&native).unwrap();
    osfs::write(&alias.join("wrong"), vec![b'x'; 100]).unwrap();
    osfs::write(&native.join("right"), b"correct").unwrap();
    assert_eq!(
        scan::summarize(&native, &CancelToken::default()).unwrap(),
        "Size: 7 B\nFiles: right"
    );
}

#[test]
fn actual_pane_refresh_reloads_sizes_and_retries_cached_read_failures() {
    use lucis_rover_core::pane::{LoadState, Pane};

    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + TIMEOUT;
        while matches!(pane.state(), LoadState::Loading) {
            assert!(
                Instant::now() < deadline,
                "Directory listing did not finish"
            );
            pane.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(pane.state(), LoadState::Ready { .. }));
    }
    fn listing(pane: &Pane) -> PaneListing {
        PaneListing {
            tab: 1,
            generation: pane.listing_generation(),
            path: pane.current().unwrap().to_path_buf(),
        }
    }
    let fixture = Fixture::new();
    let folder = fixture.0.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file"), b"old").unwrap();
    let mut pane = Pane::new(|| {});
    pane.navigate(fixture.0.clone());
    wait(&mut pane);
    pane.select_all();
    let mut model = FolderTips::default();
    let wake = Wake::new(|_| {});
    model.observe([&listing(&pane)]);
    model.request(&folder, &wake).unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(
        model
            .get(&folder)
            .flatten()
            .unwrap()
            .starts_with("Size: 3 B")
    );
    fs::write(folder.join("file"), b"changed").unwrap();
    pane.refresh();
    model.observe([&listing(&pane)]);
    assert!(model.get(&folder).is_none());
    model.request(&folder, &wake).unwrap();
    assert!(finish(&mut model).is_empty());
    wait(&mut pane);
    assert!(
        model
            .get(&folder)
            .flatten()
            .unwrap()
            .starts_with("Size: 7 B")
    );
    assert_eq!(pane.selected_entries().next().unwrap().path, folder);

    let missing = fixture.0.join("missing");
    model.request(&missing, &wake).unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(
        model
            .get(&missing)
            .flatten()
            .unwrap()
            .contains("Refresh to retry")
    );
    fs::create_dir(&missing).unwrap();
    model.request(&missing, &wake).unwrap();
    assert!(!model.query.is_busy());
    assert!(
        model
            .get(&missing)
            .flatten()
            .unwrap()
            .contains("Couldn't read")
    );
    pane.refresh();
    model.observe([&listing(&pane)]);
    model.request(&missing, &wake).unwrap();
    assert!(finish(&mut model).is_empty());
    wait(&mut pane);
    assert_eq!(model.get(&missing), Some(Some("Empty folder")));
}

#[test]
fn related_revision_retires_pending_same_path_output_without_erasing_other_caches() {
    let mut model = FolderTips::default();
    let mut listing = PaneListing {
        tab: 1,
        generation: 1,
        path: PathBuf::from(r"C:\tips\parent"),
    };
    let mut other = PaneListing {
        tab: 2,
        generation: 1,
        path: PathBuf::from(r"C:\unrelated"),
    };
    model.observe([&listing, &other]);
    let kept = Path::new(r"C:\elsewhere\kept");
    model.cache.insert(kept.into(), Some("kept summary".into()));
    let path = listing.path.join("folder");
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    model
        .request_using(&path, &wake, |_| Ok("obsolete".into()))
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    other.generation += 1;
    model.observe([&listing, &other]);
    assert!(model.current.as_ref() == Some(&path));
    listing.generation += 1;
    model.observe([&listing, &other]);
    assert!(model.current.is_none() && model.get(&path).is_none());
    model
        .request_using(&path, &Wake::new(|_| {}), |_| Ok("refreshed".into()))
        .unwrap();
    model.observe([&listing, &other]);
    assert!(model.begin_frame().is_empty() && model.get(&path) == Some(None));
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.get(&path), Some(Some("refreshed")));
    assert_eq!(model.get(kept), Some(Some("kept summary")));
}
