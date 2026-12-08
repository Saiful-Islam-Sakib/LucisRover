use super::*;
use lucis_rover_ops::osfs;
use std::{
    fs,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime},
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
            "lucis-snippets-{}-{stamp}-{}",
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
            eprintln!("Owned snippet fixture cleanup failed: {error}");
        }
    }
}

fn finish(model: &mut Snippets) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(model.begin_frame());
        if !model.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Snippet worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

fn blocked_wake(failure: Option<&'static str>) -> (Wake, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            if let Some(message) = failure {
                panic!("{message}");
            }
        }
    });
    (wake, ready_rx, release_tx)
}

#[test]
fn two_panes_keep_immutable_independent_terms_for_the_same_file() {
    let fixture = Fixture::new();
    let path = fixture.0.join("lines.txt");
    fs::write(&path, "alpha line\nbeta line\n").unwrap();
    let mut model = Snippets::default();
    let mut alpha = vec!["alpha".to_owned()];
    let beta = vec!["beta".to_owned()];
    assert!(model.request(&path, &alpha).is_none());
    alpha[0] = "changed after enqueue".into();
    assert!(model.request(&path, &beta).is_none());
    let wake = Wake::new(|_| {});
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.request(&path, &beta),
        Some(&Snippet::Line("beta line".into()))
    );
    let alpha = vec!["alpha".to_owned()];
    assert!(model.request(&path, &alpha).is_none());
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    for (terms, expected) in [(alpha, "alpha line"), (beta, "beta line")] {
        assert_eq!(
            model.request(&path, &terms),
            Some(&Snippet::Line(expected.into()))
        );
    }
    assert!(
        model
            .end_frame_using(&wake, |_, _, _| panic!("A cached context restarted"))
            .is_empty()
    );
    assert!(!model.query.is_busy());
}

#[test]
fn hidden_reads_retain_actual_exit_and_late_errors_without_repopulating_reused_keys() {
    let fixture = Fixture::new();
    let path = fixture.0.join("current.txt");
    fs::write(&path, b"fresh line").unwrap();
    let terms = vec!["line".to_owned()];
    let mut model = Snippets::default();
    let (wake, ready, release) = blocked_wake(Some("retired snippet wake failed"));
    let (token_tx, token_rx) = mpsc::channel();
    model.request(&path, &terms);
    assert!(
        model
            .end_frame_using(&wake, move |_, _, cancel| {
                token_tx.send(cancel.clone()).unwrap();
                Ok(Some("obsolete line".into()))
            })
            .is_empty()
    );
    let cancel = token_rx.recv_timeout(TIMEOUT).unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    assert!(model.begin_frame().is_empty());
    assert!(model.end_frame(&Wake::new(|_| {})).is_empty());
    assert!(cancel.is_cancelled() && model.query.is_busy());
    assert!(model.cache.is_empty());
    assert!(model.request(&path, &terms).is_none());
    assert!(
        model
            .end_frame_using(&Wake::new(|_| {}), |_, _, _| {
                panic!("The old native read has not exited")
            })
            .is_empty()
    );
    release.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired snippet wake failed"));
    assert!(model.request(&path, &terms).is_none());
    assert!(model.end_frame(&Wake::new(|_| {})).is_empty());
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.request(&path, &terms),
        Some(&Snippet::Line("fresh line".into()))
    );
}

#[test]
fn eviction_and_newest_first_budgets_cannot_release_an_actual_live_read_slot() {
    let mut model = Snippets::default();
    let terms = vec!["line".to_owned()];
    let old = Path::new("evicted-current");
    model.request(old, &terms);
    let (wake, ready, release) = blocked_wake(None);
    assert!(
        model
            .end_frame_using(&wake, |_, _, _| Ok(Some("obsolete".into())))
            .is_empty()
    );
    ready.recv_timeout(TIMEOUT).unwrap();
    for index in 0..MAX_CACHED - 1 {
        model.cache.insert(
            Key {
                path: format!("cached-{index}").into(),
                terms: terms.clone(),
            },
            Cached {
                value: Some(Snippet::Line("cached".into())),
                wanted: true,
                used: Instant::now(),
            },
        );
    }
    model
        .cache
        .get_mut(model.current.as_ref().unwrap())
        .unwrap()
        .wanted = false;
    model.request(Path::new("replacement"), &terms);
    assert!(model.query.is_busy() && model.current.is_none());
    for index in 0..MAX_QUEUED + 5 {
        model.request(Path::new(&format!("queued-{index}")), &terms);
    }
    assert!(model.cache.len() <= MAX_CACHED);
    assert_eq!(model.queued.len(), MAX_QUEUED);
    assert!(!model.cache.keys().any(|key| key.path == old));
    assert!(
        model
            .end_frame_using(&Wake::new(|_| {}), |_, _, _| {
                panic!("Eviction bypassed the actual-exit budget")
            })
            .is_empty()
    );
    release.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(!model.cache.keys().any(|key| key.path == old));
    let newest = PathBuf::from(format!("queued-{}", MAX_QUEUED + 4));
    for key in model.queued.clone() {
        model.request(&key.path, &key.terms);
    }
    let expected = newest.clone();
    assert!(
        model
            .end_frame_using(&Wake::new(|_| {}), move |path, _, _| {
                assert_eq!(path, expected);
                Ok(Some("newest line".into()))
            })
            .is_empty()
    );
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.request(&newest, &terms),
        Some(&Snippet::Line("newest line".into()))
    );
}

#[test]
fn read_and_task_failures_are_cached_errors_not_no_match_or_retry_loops() {
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing.txt");
    let terms = vec!["line".to_owned()];
    let wake = Wake::new(|_| {});
    for task_panics in [false, true] {
        let mut model = Snippets::default();
        model.request(&missing, &terms);
        let errors = if task_panics {
            model.end_frame_using(&wake, |_, _, _| panic!("controlled snippet reader failure"))
        } else {
            model.end_frame(&wake)
        };
        assert!(errors.is_empty());
        let notices = finish(&mut model);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("missing.txt"));
        let Some(Snippet::Error(error)) = model.request(&missing, &terms) else {
            panic!("A failed request has no explicit error")
        };
        if task_panics {
            assert!(error.contains("controlled snippet reader failure"));
        }
        assert!(
            model
                .end_frame_using(&wake, |_, _, _| panic!("An error retried automatically"))
                .is_empty()
        );
        assert!(!model.query.is_busy());
    }
    let no_match = fixture.0.join("no-match.txt");
    fs::write(&no_match, b"unrelated contents").unwrap();
    let mut model = Snippets::default();
    model.request(&no_match, &terms);
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.request(&no_match, &terms), Some(&Snippet::NoMatch));
}

#[test]
fn actual_pane_refresh_reloads_related_lines_and_retries_errors_without_losing_selection() {
    use lucis_rover_core::pane::{LoadState, Pane};

    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + TIMEOUT;
        while matches!(pane.state(), LoadState::Loading) {
            assert!(Instant::now() < deadline, "Listing did not finish");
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
    let path = fixture.0.join("notes.txt");
    fs::write(&path, b"old line").unwrap();
    let mut pane = Pane::new(|| {});
    pane.navigate(fixture.0.clone());
    wait(&mut pane);
    pane.click(0, false, false);
    let terms = vec!["line".to_owned()];
    let wake = Wake::new(|_| {});
    let mut model = Snippets::default();
    model.observe([&listing(&pane)]);
    model.request(&path, &terms);
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.request(&path, &terms),
        Some(&Snippet::Line("old line".into()))
    );
    fs::write(&path, b"refreshed line").unwrap();
    pane.refresh();
    model.observe([&listing(&pane)]);
    assert!(model.begin_frame().is_empty());
    assert!(model.request(&path, &terms).is_none());
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    wait(&mut pane);
    assert_eq!(
        model.request(&path, &terms),
        Some(&Snippet::Line("refreshed line".into()))
    );
    assert_eq!(pane.selected_entries().next().unwrap().path, path);

    let missing = fixture.0.join("missing.txt");
    model.request(&missing, &terms);
    assert!(model.end_frame(&wake).is_empty());
    assert_eq!(finish(&mut model).len(), 1);
    fs::write(&missing, b"line restored").unwrap();
    model.observe([&listing(&pane)]);
    assert!(matches!(
        model.request(&missing, &terms),
        Some(Snippet::Error(error)) if error.contains("Refresh to retry")
    ));
    assert!(model.end_frame(&wake).is_empty());
    assert!(!model.query.is_busy());
    pane.refresh();
    model.observe([&listing(&pane)]);
    assert!(model.begin_frame().is_empty());
    assert!(model.request(&missing, &terms).is_none());
    assert!(model.end_frame(&wake).is_empty());
    assert!(finish(&mut model).is_empty());
    wait(&mut pane);
    assert_eq!(
        model.request(&missing, &terms),
        Some(&Snippet::Line("line restored".into()))
    );
    assert_eq!(pane.selected_entries().next().unwrap().path, path);
}

#[test]
fn scoped_changes_reject_old_queued_lines_but_retain_unrelated_and_repeated_contexts() {
    let fixture = Fixture::new();
    let related = fixture.0.join("related");
    let other = fixture.0.join("other");
    fs::create_dir(&related).unwrap();
    fs::create_dir(&other).unwrap();
    let path = related.join("notes.txt");
    let kept = fixture.0.join("kept.txt");
    fs::write(&path, b"old line").unwrap();
    fs::write(&kept, b"kept line").unwrap();
    let terms = vec!["line".to_owned()];
    let mut listing = PaneListing {
        tab: 1,
        generation: 1,
        path: related,
    };
    let mut unrelated = PaneListing {
        tab: 2,
        generation: 1,
        path: other,
    };
    for operation in [false, true] {
        fs::write(&path, b"old line").unwrap();
        let mut model = Snippets::default();
        model.observe([&listing, &unrelated]);
        model.request(&kept, &terms);
        assert!(model.end_frame(&Wake::new(|_| {})).is_empty());
        assert!(finish(&mut model).is_empty());
        let (wake, ready, release) = blocked_wake(None);
        model.request(&path, &terms);
        assert!(model.end_frame(&wake).is_empty());
        ready.recv_timeout(TIMEOUT).unwrap();
        fs::write(&path, b"refreshed line").unwrap();
        unrelated.generation += 1;
        model.observe([&listing, &unrelated]);
        assert_eq!(model.current.as_ref().unwrap().path, path);
        if operation {
            let mut changes = Changes::default();
            changes.include(&path);
            model.invalidate_related(&changes);
        } else {
            listing.generation += 1;
            model.observe([&listing, &unrelated]);
        }
        assert!(model.query.is_busy() && model.current.is_none());
        assert!(model.begin_frame().is_empty());
        assert!(model.request(&path, &terms).is_none());
        model.observe([&listing, &unrelated]);
        assert!(
            model
                .end_frame_using(&Wake::new(|_| {}), |_, _, _| {
                    panic!("Invalidation bypassed actual-exit ownership")
                })
                .is_empty()
        );
        release.send(()).unwrap();
        assert!(finish(&mut model).is_empty());
        assert!(model.request(&path, &terms).is_none());
        assert!(model.end_frame(&Wake::new(|_| {})).is_empty());
        assert!(finish(&mut model).is_empty());
        assert_eq!(
            model.request(&path, &terms),
            Some(&Snippet::Line("refreshed line".into()))
        );
        assert_eq!(
            model.request(&kept, &terms),
            Some(&Snippet::Line("kept line".into()))
        );
    }
}

#[test]
fn guarded_reads_keep_unknown_text_limits_and_document_decoding_with_cancellation() {
    let fixture = Fixture::new();
    let terms = vec!["needle".to_owned()];
    let cancel = CancelToken::default();
    let unknown = fixture.0.join("notes.unknown-extension");
    let mut text = "x".repeat(lucis_rover_content::extract::MAX_CHARS + 10);
    text.push_str("\nneedle after the recognized-text truncation boundary");
    fs::write(&unknown, text).unwrap();
    assert_eq!(
        scan::read(&unknown, &terms, &cancel).unwrap(),
        Some("needle after the recognized-text truncation boundary".into())
    );
    let html = fixture.0.join("document.html");
    fs::write(&html, b"<p>needle <b>document</b> line</p>").unwrap();
    assert_eq!(
        scan::read(&html, &terms, &cancel).unwrap(),
        Some("needle document line".into())
    );
    let large = fixture.0.join("oversized.unknown-extension");
    fs::File::create(&large)
        .unwrap()
        .set_len(lucis_rover_content::extract::MAX_TEXT_BYTES + 1)
        .unwrap();
    assert_eq!(scan::read(&large, &terms, &cancel).unwrap(), None);
    cancel.cancel();
    assert!(
        scan::read(&fixture.0.join("never-opened"), &terms, &cancel)
            .unwrap_err()
            .contains("cancelled")
    );
}

#[cfg(windows)]
#[test]
fn guarded_reads_use_native_selected_names_instead_of_unicode_or_trimmed_aliases() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let fixture = Fixture::new();
    let terms = vec!["selected".to_owned()];
    for (native, alias) in [
        (OsString::from("literal. "), OsString::from("literal")),
        (
            OsString::from_wide(&[b'x' as u16, 0xD800]),
            OsString::from("x\u{fffd}"),
        ),
    ] {
        let native = fixture.0.join(native);
        let alias = fixture.0.join(alias);
        osfs::create_dir(&native).unwrap();
        osfs::create_dir(&alias).unwrap();
        let path = native.join("notes.txt");
        let foreign = alias.join("notes.txt");
        osfs::write(&path, b"selected native line").unwrap();
        osfs::write(&foreign, b"foreign display-alias bytes").unwrap();
        assert_eq!(
            scan::read(&path, &terms, &CancelToken::default()).unwrap(),
            Some("selected native line".into())
        );
        assert_eq!(
            osfs::read(&foreign).unwrap(),
            b"foreign display-alias bytes"
        );
    }
    let native = fixture.0.join("notes.txt. ");
    let alias = fixture.0.join("notes.txt");
    osfs::write(&native, b"selected literal leaf").unwrap();
    osfs::write(&alias, b"foreign trimmed leaf").unwrap();
    assert_eq!(
        scan::read(&native, &terms, &CancelToken::default()).unwrap(),
        Some("selected literal leaf".into())
    );
    assert_eq!(osfs::read(&alias).unwrap(), b"foreign trimmed leaf");
}
