use super::*;
use std::{
    fs,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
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
            "lucis-advanced-search-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fs::write(fixture.0.join("left.rs"), b"hello other\n").unwrap();
        fs::write(fixture.0.join("right.rs"), b"hello friend\n").unwrap();
        fs::write(fixture.0.join("ignored.txt"), b"hello friend\n").unwrap();
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned advanced-search fixture cleanup failed: {error}");
        }
    }
}

fn request(root: &Path) -> SearchRequest {
    SearchRequest::new(SearchOptions {
        root: root.to_path_buf(),
        name_pattern: "*.rs".into(),
        content_pattern: "friend".into(),
        ..Default::default()
    })
    .unwrap()
}

fn finish(state: &mut SearchState) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(state.poll());
        if !state.running() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Advanced search did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn reopening_an_active_drawer_preserves_its_root() {
    let fixture = Fixture::new();
    let root = fixture.0.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (queued_tx, queued_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            queued_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    let query = request(&fixture.0);
    let mut state = SearchState::default();
    state.toggle(root.clone());
    state
        .start_worker(&wake, target(), move |cancel, on_hit| {
            let mut report =
                search::run_best_with(query, Engines::default(), cancel.flag(), on_hit);
            started_tx.send(()).unwrap();
            let deadline = Instant::now() + TIMEOUT;
            while !cancel.is_cancelled() {
                assert!(Instant::now() < deadline, "Search stop was not delivered");
                thread::sleep(Duration::from_millis(1));
            }
            report.cancelled = true;
            report
        })
        .unwrap();
    started_rx.recv_timeout(TIMEOUT).unwrap();
    state.close();
    state.toggle(r"C:\different".into());
    queued_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(state.open && state.running() && state.stopping());
    assert_eq!(state.form.root.value().as_ref(), root);
    assert!(state.poll().is_none() && state.report.is_none());
    assert!(
        state
            .start_worker(&Wake::new(|_| {}), target(), |_, _| {
                panic!("An overlapping advanced search was started")
            })
            .is_err()
    );
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    assert!(state.open && !state.stopping());
    assert_eq!(state.form.root.value().as_ref(), root);
    let report = state.report.as_ref().unwrap();
    assert!(report.cancelled && !report.indexed);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, fixture.0.join("right.rs"));
}

#[test]
fn closing_before_a_read_cancels_the_real_backend_and_polls_while_hidden() {
    let fixture = Fixture::new();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut state = SearchState::default();
    state.toggle(fixture.0.clone());
    let query = request(&fixture.0);
    state
        .start_worker(&Wake::new(|_| {}), target(), move |cancel, on_hit| {
            started_tx.send(cancel.clone()).unwrap();
            release_rx.recv_timeout(TIMEOUT).unwrap();
            search::run_best_with(query, Engines::default(), cancel.flag(), on_hit)
        })
        .unwrap();
    let cancel = started_rx.recv_timeout(TIMEOUT).unwrap();
    state.close();
    assert!(cancel.is_cancelled() && state.running() && !state.open);
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    assert!(!state.open);
    let report = state.report.as_ref().unwrap();
    assert!(report.cancelled && report.results.is_empty());
    assert_eq!(report.error_count, 0);
}

#[test]
fn work_and_late_wake_failures_remain_visible_while_closed_and_allow_retry() {
    let fixture = Fixture::new();
    let mut state = SearchState::default();
    for late in [false, true] {
        let owner = thread::current().id();
        let wake = Wake::new(move |_| {
            if late && thread::current().id() != owner {
                panic!("advanced search final wake failure");
            }
        });
        let query = request(&fixture.0);
        state
            .start_worker(&wake, target(), move |cancel, on_hit| {
                if !late {
                    panic!("advanced search work failure");
                }
                search::run_best_with(query, Engines::default(), cancel.flag(), on_hit)
            })
            .unwrap();
        state.close();
        let notices = finish(&mut state);
        assert_eq!(notices.len(), 1);
        let error = state.error.as_deref().unwrap();
        assert!(error.contains("advanced-search") && error.contains("failure"));
        assert!(state.report.is_none() && !state.open);
        assert!(state.poll().is_none() && state.error.is_some());

        state
            .start(
                request(&fixture.0),
                Engines::default(),
                target(),
                &Wake::new(|_| {}),
            )
            .unwrap();
        assert!(state.error.is_none());
        assert!(finish(&mut state).is_empty());
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.results.len(), 1);
        assert_eq!(report.results[0].path, fixture.0.join("right.rs"));
        // The file list gets the same hit as a full entry, once.
        let found = state.take_found().unwrap();
        assert_eq!(found.entries.len(), 1);
        assert_eq!(found.entries[0].path, fixture.0.join("right.rs"));
        assert_eq!(found.entries[0].size, Some(13));
        assert!(state.take_found().is_none());
    }
}

#[test]
fn real_directory_failures_keep_the_report_diagnostics_after_repeated_queries() {
    let fixture = Fixture::new();
    let mut state = SearchState::default();
    let wake = Wake::new(|_| {});
    state
        .start(request(&fixture.0), Engines::default(), target(), &wake)
        .unwrap();
    assert!(finish(&mut state).is_empty());
    assert_eq!(state.report.as_ref().unwrap().results.len(), 1);
    let missing = fixture.0.join("missing");
    state
        .start(request(&missing), Engines::default(), target(), &wake)
        .unwrap();
    // The page opens at once, empty.
    let opened = state.take_found().unwrap();
    assert!(state.report.is_none() && opened.first && opened.entries.is_empty());
    assert!(finish(&mut state).is_empty());
    let report = state.report.as_ref().unwrap();
    assert!(report.results.is_empty() && !report.cancelled && !report.indexed);
    assert_eq!(report.error_count, 1);
    assert_eq!(report.errors.len(), 1);
    assert!(report.errors[0].contains(&missing.display().to_string()));
    assert!(state.error.is_none());
}

#[test]
fn results_reach_the_list_in_batches_while_the_search_runs() {
    let fixture = Fixture::new();
    let (a, b, c) = (
        fixture.0.join("left.rs"),
        fixture.0.join("right.rs"),
        fixture.0.join("ignored.txt"),
    );
    let (release_tx, release_rx) = mpsc::channel();
    let mut state = SearchState::default();
    let hits = [a.clone(), b.clone()];
    let last = c.clone();
    state
        .start_worker(&Wake::new(|_| {}), target(), move |_, on_hit| {
            on_hit(&hits[0]);
            thread::sleep(BATCH_EVERY + Duration::from_millis(20));
            on_hit(&hits[1]);
            release_rx.recv_timeout(TIMEOUT).unwrap();
            on_hit(&last);
            SearchReport::default()
        })
        .unwrap();
    let opened = state.take_found().unwrap();
    assert!(opened.first && opened.entries.is_empty());
    let deadline = Instant::now() + TIMEOUT;
    let batch = loop {
        state.poll();
        if let Some(found) = state.take_found() {
            break found;
        }
        assert!(Instant::now() < deadline, "No batch arrived");
        thread::sleep(Duration::from_millis(1));
    };
    let paths = |found: &Found| {
        found
            .entries
            .iter()
            .map(|e| e.path.clone())
            .collect::<Vec<_>>()
    };
    assert!(!batch.first && state.running());
    assert_eq!(paths(&batch), [a, b]);
    release_tx.send(()).unwrap();
    assert!(finish(&mut state).is_empty());
    let rest = state.take_found().unwrap();
    assert!(!rest.first);
    assert_eq!(paths(&rest), [c]);
}

#[test]
fn parses_sizes() {
    assert_eq!(parse_size(""), Ok(None));
    assert_eq!(parse_size("10"), Ok(Some(10 << 20)));
    assert_eq!(parse_size("1.5 GB"), Ok(Some(3 << 29)));
    assert_eq!(parse_size("512kb"), Ok(Some(512 << 10)));
    assert_eq!(parse_size("7 b"), Ok(Some(7)));
    assert!(parse_size("ten").is_err());
    assert!(parse_size("5 parsecs").is_err());
}

#[test]
fn hidden_search_drives_owned_scope_reads_and_preserves_failed_source_walk_results() {
    let fixture = Fixture::new();
    let mut state = SearchState {
        scopes: crate::services::search_scopes::Queries::with_read(std::sync::Arc::new(|_, _| {
            Err("owned hidden scope failure".into())
        })),
        ..SearchState::default()
    };
    state
        .start(
            request(&fixture.0),
            Engines {
                windows_search: true,
                ..Engines::default()
            },
            target(),
            &Wake::new(|_| {}),
        )
        .unwrap();
    assert!(!state.open);
    let notices = finish(&mut state);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("owned hidden scope failure"));
    assert!(
        state
            .error
            .as_deref()
            .unwrap()
            .contains("owned hidden scope failure")
    );
    let report = state.report.as_ref().unwrap();
    assert!(!report.indexed && !report.cancelled);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, fixture.0.join("right.rs"));
    assert!(
        report
            .note
            .as_deref()
            .unwrap()
            .contains("owned hidden scope failure")
    );
}

#[test]
fn custom_dates_include_the_whole_end_day() {
    let f = Form {
        root: PathBuf::from("C:\\").into(),
        date: DatePreset::Custom,
        date_from: "2024-01-01".into(),
        date_to: "2024-01-01".into(),
        ..Form::default()
    };
    let (from, to) = options(&f).unwrap().modified;
    let span = to.unwrap().duration_since(from.unwrap()).unwrap();
    assert_eq!(span, Duration::from_secs(86_400));
    let bad = Form {
        date_from: "01/02/2024".into(),
        ..f
    };
    assert!(options(&bad).is_err());
}

#[test]
fn old_saved_searches_still_load() {
    let old = r#"[{"label":"x \u00b7 src","root":"C:\\src","name_pattern":"*.rs",
        "content_pattern":"","regex":false,"include_hidden":true}]"#;
    let saved: Vec<SavedSearch> = serde_json::from_str(old).unwrap();
    assert_eq!(saved[0].form.name_pattern, "*.rs");
    assert!(saved[0].form.include_hidden);
    assert_eq!(saved[0].form.kind, FileKind::Any);
    assert_eq!(saved[0].form.root.value().as_ref(), Path::new(r"C:\src"));
    assert_eq!(serde_json::to_value(&saved).unwrap()[0]["root"], r"C:\src");
}

#[cfg(windows)]
#[test]
fn saved_literal_search_root_does_not_read_its_trimmed_sibling() {
    use lucis_rover_core::path::os_path;

    let fixture = Fixture::new();
    let root = fixture.0.join("selected ");
    let sibling = fixture.0.join("selected");
    fs::create_dir(os_path(&root)).unwrap();
    fs::create_dir(&sibling).unwrap();
    let selected = root.join("match.rs");
    let foreign = sibling.join("match.rs");
    fs::write(os_path(&selected), b"selected friend\n").unwrap();
    fs::write(&foreign, b"foreign friend\n").unwrap();
    let saved = fixture.0.join("saved-form.json");
    fs::write(
        &saved,
        serde_json::to_vec(&serde_json::json!({
            "root": root.to_str().unwrap(),
            "name_pattern": "*.rs",
            "content_pattern": "friend"
        }))
        .unwrap(),
    )
    .unwrap();
    let mut state = SearchState {
        form: serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap(),
        ..SearchState::default()
    };
    state
        .start(
            SearchRequest::new(options(&state.form).unwrap()).unwrap(),
            Engines::default(),
            target(),
            &Wake::new(|_| {}),
        )
        .unwrap();
    assert!(finish(&mut state).is_empty());
    let report = state.report.as_ref().unwrap();
    assert_eq!(report.error_count, 0, "{:?}", report.errors);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, selected);
    assert_eq!(fs::read(os_path(&selected)).unwrap(), b"selected friend\n");
    assert_eq!(fs::read(&foreign).unwrap(), b"foreign friend\n");
}

#[cfg(windows)]
#[test]
fn selected_native_search_root_survives_restart_until_explicitly_edited() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let fixture = Fixture::new();
    let root = fixture.0.join(OsString::from_wide(&[0xd800]));
    let alias = PathBuf::from(root.to_string_lossy().as_ref());
    fs::create_dir(&root).unwrap();
    fs::create_dir(&alias).unwrap();
    let selected = root.join("match.rs");
    let foreign = alias.join("match.rs");
    fs::write(&selected, b"selected friend\n").unwrap();
    fs::write(&foreign, b"foreign friend\n").unwrap();
    let mut state = SearchState::default();
    state.toggle(root.clone());
    state.form.name_pattern = "*.rs".into();
    state.form.content_pattern = "friend".into();
    let original = SavedSearch {
        label: "Owned native search".into(),
        form: state.form.clone(),
    };
    let saved = fixture.0.join("saved-native.json");
    fs::write(&saved, serde_json::to_vec(&vec![original.clone()]).unwrap()).unwrap();
    let restored: Vec<SavedSearch> = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
    assert!(restored[0] == original);
    state.form = restored.into_iter().next().unwrap().form;
    for (edited, expected) in [(false, &selected), (true, &foreign)] {
        if edited {
            state.form.root.apply_edit();
            assert!(state.form != original.form);
            assert_eq!(
                serde_json::to_value(&state.form).unwrap()["root"],
                alias.to_str().unwrap()
            );
        }
        state
            .start(
                SearchRequest::new(options(&state.form).unwrap()).unwrap(),
                Engines::default(),
                target(),
                &Wake::new(|_| {}),
            )
            .unwrap();
        assert!(finish(&mut state).is_empty());
        let report = state.report.as_ref().unwrap();
        assert_eq!(report.error_count, 0, "{:?}", report.errors);
        assert_eq!(report.results.len(), 1);
        assert_eq!(&report.results[0].path, expected);
    }
    assert_eq!(fs::read(&selected).unwrap(), b"selected friend\n");
    assert_eq!(fs::read(&foreign).unwrap(), b"foreign friend\n");
}

#[test]
fn an_empty_folder_searches_the_current_folder() {
    let current = PathBuf::from(r"C:\current");
    let f = Form {
        name_pattern: "*.rs".into(),
        ..Form::default()
    };
    assert_eq!(
        super::request(&f, current.clone()).ok().unwrap().root,
        current
    );
    let typed = Form {
        root: PathBuf::from(r"C:\typed").into(),
        ..f
    };
    assert_eq!(
        super::request(&typed, current).ok().unwrap().root,
        PathBuf::from(r"C:\typed")
    );
}

#[test]
fn form_errors_name_their_field_and_hide_after_an_edit() {
    let current = PathBuf::from(r"C:\current");
    let field = |f: &Form| super::request(f, current.clone()).err().map(|e| e.0);
    assert_eq!(field(&Form::default()), Some(Field::Criteria));
    let regex = Form {
        content_pattern: "(".into(),
        regex: true,
        ..Form::default()
    };
    assert_eq!(field(&regex), Some(Field::Content));
    let dates = Form {
        date: DatePreset::Custom,
        date_from: "2024-02-01".into(),
        date_to: "2024-01-01".into(),
        ..Form::default()
    };
    assert_eq!(field(&dates), Some(Field::Dates));
    let bad_date = Form {
        date_from: "01/02/2024".into(),
        ..dates
    };
    assert_eq!(field(&bad_date), Some(Field::Dates));
    let sizes = Form {
        size: SizePreset::Custom,
        size_min: "10 MB".into(),
        size_max: "1 MB".into(),
        ..Form::default()
    };
    assert_eq!(field(&sizes), Some(Field::Sizes));
    let bad_size = Form {
        size_max: "lots".into(),
        ..sizes
    };
    assert_eq!(field(&bad_size), Some(Field::Sizes));
    assert_eq!(field(&Form::default()), Some(Field::Criteria));
    let no_root = Form {
        name_pattern: "x".into(),
        ..Form::default()
    };
    assert_eq!(
        super::request(&no_root, PathBuf::new()).err().map(|e| e.0),
        Some(Field::Root)
    );

    let mut state = SearchState::default();
    let (field, message) = super::request(&state.form, current.clone()).err().unwrap();
    state.invalid = Some(Invalid {
        field,
        message,
        form: state.form.clone(),
    });
    assert!(state.invalid_at(Field::Criteria).is_some());
    assert!(state.invalid_at(Field::Root).is_none());
    state.form.name_pattern.push('a');
    assert!(state.invalid_at(Field::Criteria).is_none());
}

/// Where test searches would be shown: side 0, tab 0.
fn target() -> Found {
    Found::target(&Form::default(), PathBuf::new(), 0, 0)
}

#[test]
fn the_results_page_is_named_after_the_search_and_hovers_plain_text_only() {
    let mut f = Form {
        content_pattern: " next steps ".into(),
        ..Form::default()
    };
    let found = Found::target(&f, PathBuf::from(r"C:\owned"), 1, 7);
    assert_eq!(found.label, "Search in files: next steps");
    assert_eq!(found.content_terms, ["next steps"]);
    assert_eq!((found.side, found.tab), (1, 7));
    f.name_pattern = "report".into();
    f.regex = true;
    let found = Found::target(&f, PathBuf::new(), 0, 0);
    assert_eq!(found.label, "Search in files: report");
    assert!(
        found.content_terms.is_empty(),
        "a regex has no literal terms"
    );
}
