use super::*;
use crate::archive::tests::Temp;
use lucis_rover_core::pane::Pane;
use std::{
    fs, io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);
const OPTIONS: Options = Options {
    hidden: false,
    protected: false,
};

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "column listing did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn context(tab: u64, generation: u64, path: &Path) -> PaneListing {
    PaneListing {
        tab,
        generation,
        path: path.to_path_buf(),
    }
}

fn frame(cache: &mut ColumnCache, panes: &[PaneListing], paths: &[&Path]) -> Vec<Status> {
    cache.begin_frame(panes);
    let results = paths
        .iter()
        .map(|path| cache.request(path, OPTIONS, &Wake::new(|_| {})))
        .collect();
    cache.end_frame();
    results
}

fn settle(cache: &mut ColumnCache, panes: &[PaneListing], paths: &[&Path]) -> Vec<Arc<Listing>> {
    let mut result = Vec::new();
    until(|| {
        let statuses = frame(cache, panes, paths);
        for status in &statuses {
            if let Status::Failed(error) = status {
                panic!("unexpected listing failure: {error}");
            }
        }
        if statuses
            .iter()
            .any(|status| matches!(status, Status::Loading))
        {
            return false;
        }
        result = statuses
            .into_iter()
            .map(|status| match status {
                Status::Ready(listing) => listing,
                _ => unreachable!(),
            })
            .collect();
        true
    });
    result
}

fn start(
    cache: &mut ColumnCache,
    path: &Path,
    options: Options,
    wake: &Wake,
    work: impl FnOnce(&CancelToken) -> ListResult + Send + 'static,
) -> Status {
    cache.request_using(path, options, || {
        let cancel = CancelToken::default();
        let control = cancel.clone();
        tasks::spawn("column-listing", wake, cancel, move || work(&control))
    })
}

fn one(entry: Entry) -> Listing {
    Listing {
        entries: vec![entry],
        skipped: None,
    }
}

#[test]
fn replaced_evicted_refreshed_and_refiltered_requests_never_accept_old_same_path_results() {
    for mode in ["invalidate", "evict", "refresh", "options"] {
        let temp = Temp::new("columns-retained-request");
        let old_path = temp.0.join("old.txt");
        let fresh_path = temp.0.join("fresh.txt");
        fs::write(&old_path, b"old").unwrap();
        fs::write(&fresh_path, b"fresh").unwrap();
        let old = Entry::from_path(&old_path).unwrap();
        let fresh = Entry::from_path(&fresh_path).unwrap();
        let mut cache = ColumnCache::default();
        let mut generation = 1;
        cache.begin_frame(&[context(1, generation, &temp.0)]);
        let (entered, token) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let old_finished = Arc::new(AtomicBool::new(false));
        let finished = old_finished.clone();
        let wake = Wake::new(move |delay| {
            if delay.is_zero() {
                finished.store(true, Ordering::Release);
            }
        });
        start(&mut cache, &temp.0, OPTIONS, &wake, move |cancel| {
            entered.send(cancel.clone()).unwrap();
            blocked.recv_timeout(WAIT).unwrap();
            Ok(one(old))
        });
        let control = token.recv_timeout(WAIT).unwrap();
        cache.end_frame();
        let mut options = OPTIONS;
        match mode {
            "invalidate" => cache.invalidate(),
            "evict" => {
                cache.begin_frame(&[]);
                cache.end_frame();
            }
            "refresh" => {
                generation += 1;
                cache.begin_frame(&[context(1, generation, &temp.0)]);
            }
            "options" => options.hidden = true,
            _ => unreachable!(),
        }
        cache.begin_frame(&[context(1, generation, &temp.0)]);
        start(
            &mut cache,
            &temp.0,
            options,
            &Wake::new(|_| {}),
            move |_| Ok(one(fresh)),
        );
        assert!(control.is_cancelled(), "{mode} did not cancel its old task");
        let mut accepted = None;
        until(|| {
            cache.poll();
            if let Status::Ready(listing) = cache.request(&temp.0, options, &Wake::new(|_| {})) {
                accepted = Some(listing);
                true
            } else {
                false
            }
        });
        assert_eq!(accepted.unwrap().entries[0].path, fresh_path);
        release.send(()).unwrap();
        until(|| old_finished.load(Ordering::Acquire));
        cache.poll();
        let Status::Ready(listing) = cache.request(&temp.0, options, &Wake::new(|_| {})) else {
            panic!("a retired result replaced the current listing");
        };
        assert_eq!(listing.entries[0].path, fresh_path, "{mode}");
    }
}

#[test]
fn both_visible_panes_retain_their_own_listings_without_restarting_each_others_tasks() {
    let temp = Temp::new("columns-visible-union");
    let left = temp.0.join("left");
    let right = temp.0.join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    fs::write(left.join("left.txt"), b"left").unwrap();
    fs::write(right.join("right.txt"), b"right").unwrap();
    let panes = [context(1, 1, &left), context(2, 1, &right)];
    let mut cache = ColumnCache::default();
    let original = settle(&mut cache, &panes, &[&left, &right]);
    for _ in 0..5 {
        let next = settle(&mut cache, &panes, &[&right, &left]);
        assert!(Arc::ptr_eq(&next[1], &original[0]));
        assert!(Arc::ptr_eq(&next[0], &original[1]));
    }
    settle(&mut cache, &panes[..1], &[&left]);
    assert!(cache.lists.contains_key(&left));
    assert!(!cache.lists.contains_key(&right));
}

#[test]
fn pane_refresh_and_operation_scopes_reload_parent_and_preview_but_keep_unrelated_listings() {
    let temp = Temp::new("columns-related-refresh");
    let parent = temp.0.join("parent");
    let current = parent.join("current");
    let preview = current.join("preview");
    let unrelated = temp.0.join("unrelated");
    fs::create_dir_all(&preview).unwrap();
    fs::create_dir(&unrelated).unwrap();
    let mut pane = Pane::new(|| {});
    pane.navigate(current.clone());
    let mut panes = [
        context(1, pane.listing_generation(), &current),
        context(2, 1, &unrelated),
    ];
    let mut cache = ColumnCache::default();
    let original = settle(&mut cache, &panes, &[&parent, &preview, &unrelated]);
    fs::write(parent.join("new-sibling.txt"), b"sibling").unwrap();
    fs::write(preview.join("new-child.txt"), b"child").unwrap();
    pane.refresh();
    panes[0].generation = pane.listing_generation();
    let refreshed = settle(&mut cache, &panes, &[&parent, &preview, &unrelated]);
    assert!(
        refreshed[0]
            .entries
            .iter()
            .any(|entry| entry.path == parent.join("new-sibling.txt"))
    );
    assert_eq!(refreshed[1].entries[0].path, preview.join("new-child.txt"));
    assert!(Arc::ptr_eq(&original[2], &refreshed[2]));
    fs::write(preview.join("operation-output.txt"), b"confirmed output").unwrap();
    let mut changes = Changes::default();
    changes.include(&preview.join("operation-output.txt"));
    cache.invalidate_related(&changes);
    let changed = settle(&mut cache, &panes, &[&parent, &preview, &unrelated]);
    assert!(
        changed[1]
            .entries
            .iter()
            .any(|entry| entry.path == preview.join("operation-output.txt"))
    );
    assert!(Arc::ptr_eq(&refreshed[2], &changed[2]));
}

#[test]
fn native_read_spawn_and_late_task_failures_are_explicit_and_require_refresh() {
    let temp = Temp::new("columns-failures");
    let missing = temp.0.join("missing");
    let mut cache = ColumnCache::default();
    cache.request(&missing, OPTIONS, &Wake::new(|_| {}));
    until(|| {
        cache.poll();
        matches!(
            cache.request(&missing, OPTIONS, &Wake::new(|_| {})),
            Status::Failed(_)
        )
    });
    fs::create_dir(&missing).unwrap();
    assert!(matches!(
        cache.request(&missing, OPTIONS, &Wake::new(|_| {})),
        Status::Failed(_)
    ));
    cache.invalidate();
    assert!(settle(&mut cache, &[], &[&missing])[0].entries.is_empty());

    cache.invalidate();
    let status = cache.request_using(&missing, OPTIONS, || {
        Err(TaskError::Spawn {
            name: "column-listing".into(),
            error: io::Error::other("injected spawn failure"),
        })
    });
    let Status::Failed(error) = status else {
        panic!("spawn failure appeared to be loading or empty");
    };
    assert!(error.contains("column-listing") && error.contains("injected spawn failure"));
    for late in [false, true] {
        cache.invalidate();
        let wake = Wake::new(move |delay| {
            if late && delay.is_zero() {
                panic!("late listing wake failed");
            }
        });
        start(&mut cache, &missing, OPTIONS, &wake, move |_| {
            assert!(late, "column enumeration failed");
            Ok(Listing {
                entries: Vec::new(),
                skipped: None,
            })
        });
        let mut failure = None;
        until(|| {
            cache.poll();
            if let Status::Failed(error) = cache.request(&missing, OPTIONS, &Wake::new(|_| {})) {
                failure = Some(error);
                true
            } else {
                false
            }
        });
        let failure = failure.unwrap();
        assert!(failure.contains("column-listing"));
        assert!(failure.contains(if late {
            "late listing wake failed"
        } else {
            "column enumeration failed"
        }));
    }
}

#[test]
fn partial_enumeration_keeps_valid_entries_and_an_explicit_bounded_diagnostic() {
    let temp = Temp::new("columns-partial-read");
    fs::write(temp.0.join("readable.txt"), b"readable").unwrap();
    let directory = [
        Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        Err(io::Error::other("later enumeration failure")),
    ]
    .into_iter()
    .chain(fs::read_dir(&temp.0).unwrap());
    let listing = collect_entries(&temp.0, OPTIONS, &CancelToken::default(), directory).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, temp.0.join("readable.txt"));
    let skipped = listing.skipped.unwrap();
    assert_eq!(skipped.count, 2);
    assert_eq!(skipped.first.kind, FsErrorKind::PermissionDenied);
    let cancel = CancelToken::default();
    cancel.cancel();
    let Err(error) = list_folder(&temp.0.join("missing"), OPTIONS, &cancel) else {
        panic!("cancelled listing accessed the filesystem or claimed an empty success");
    };
    assert_eq!(error.kind, FsErrorKind::Cancelled);
}

#[cfg(windows)]
#[test]
fn native_and_special_names_preserve_selected_paths_and_natural_folder_first_order() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let temp = Temp::new("columns-native");
    let folder = temp
        .0
        .join(OsString::from_wide(&[0xd800, b'.'.into(), b' '.into()]));
    fs::create_dir(os_path(&folder)).unwrap();
    let native = folder.join(OsString::from_wide(&[0xd801, b'.'.into(), b' '.into()]));
    fs::write(os_path(&native), b"native bytes").unwrap();
    fs::write(os_path(&folder.join("file10.txt")), b"ten").unwrap();
    fs::write(os_path(&folder.join("file2.txt")), b"two").unwrap();
    fs::create_dir(os_path(&folder.join("z-folder"))).unwrap();
    let listing = list_folder(&folder, OPTIONS, &CancelToken::default()).unwrap();
    assert!(listing.skipped.is_none());
    assert_eq!(listing.entries[0].path, folder.join("z-folder"));
    let two = listing
        .entries
        .iter()
        .position(|entry| entry.path == folder.join("file2.txt"))
        .unwrap();
    let ten = listing
        .entries
        .iter()
        .position(|entry| entry.path == folder.join("file10.txt"))
        .unwrap();
    assert!(two < ten);
    let entry = listing
        .entries
        .iter()
        .find(|entry| entry.path == native)
        .unwrap();
    assert_eq!(entry.name, native.file_name().unwrap());
    assert_eq!(entry.size, Some(12));
    assert_eq!(fs::read(os_path(&entry.path)).unwrap(), b"native bytes");
    lucis_rover_ops::platform::remove_all(&folder).unwrap();
}
