use super::*;
use std::{fs, time::SystemTime};

struct Fixture(PathBuf);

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
        Self(root)
    }

    fn shared(&self) -> Shared {
        let source = self.0.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("inside.txt"), b"needle inside").unwrap();
        let built = lucis_rover_index::walk::build(
            &[source],
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap();
        Shared {
            searcher: Mutex::new(None),
            phase: Mutex::new(Phase::Starting),
            docs: AtomicU64::new(0),
            done: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            current: Mutex::new(String::new()),
            stop: AtomicBool::new(false),
            rebuild: AtomicBool::new(false),
            changes: AtomicU64::new(0),
            excludes: Mutex::new(Excludes::default()),
            names: index_svc::Shared::fixture(built.index),
            repaint: egui::Context::default(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned content-service fixture cleanup failed: {error}");
        }
    }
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
            fs::create_dir(cache.join("state.tmp")).unwrap();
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
    *shared.searcher.lock().unwrap() = Some(store.reader());
    shared.set_phase(Phase::Ready);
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
    assert!(!shared.covers(&inside));
    assert!(!shared.covers(&fixture.0));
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
