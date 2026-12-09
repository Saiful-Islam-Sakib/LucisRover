use super::*;
use crate::everything::{Hit, Info};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::AtomicU64,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-content-candidates-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"needle in owned data").unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned content-candidate cleanup failed: {error}");
        }
    }
}

fn ready() -> ReadStatus {
    ReadStatus::Ready(Some(Info {
        version: "owned fixture".into(),
        db_loaded: true,
    }))
}

fn reply(path: PathBuf) -> QueryStatus {
    QueryStatus::Ready(Results {
        total: 1,
        hits: vec![Hit {
            path,
            is_dir: false,
            size: Some(20),
            modified: None,
            attributes: 0,
        }],
    })
}

#[test]
fn failed_backends_preserve_other_candidates_and_explicit_bounded_diagnostics() {
    let fixture = Fixture::new();
    let path = fixture.file("readable.txt");
    let terms = vec!["needle".into()];
    let cancel = AtomicBool::new(false);
    let request = Request {
        root: &fixture.0,
        terms: &terms,
        cancel: &cancel,
    };
    let mut found = Vec::new();
    let errors = request.run_using(
        || Err(format!("owned cache failure: {}", "x".repeat(4_096))),
        true,
        |_| Ok(ready()),
        |_, _, _, _| Ok(reply(path.clone())),
        |entries, _| {
            found.extend(entries.into_iter().map(|entry| entry.path));
            true
        },
    );
    assert_eq!(found.as_slice(), std::slice::from_ref(&path));
    let message = errors.message().unwrap();
    assert!(message.contains("Content index: owned cache failure"));
    assert!(message.ends_with("...") && message.len() < 1_100);

    found.clear();
    let errors = request.run_using(
        || Ok(Some(vec![path.clone()])),
        true,
        |_| Ok(ready()),
        |_, _, _, _| Err("owned query timeout".into()),
        |entries, _| {
            found.extend(entries.into_iter().map(|entry| entry.path));
            true
        },
    );
    assert_eq!(found, [path]);
    assert!(
        errors
            .message()
            .unwrap()
            .contains("Everything query: owned query timeout")
    );
}

#[test]
fn missing_loading_failed_and_cancelled_statuses_remain_distinct() {
    let fixture = Fixture::new();
    let terms = vec!["needle".into()];
    for (status, expected) in [
        (Ok(ReadStatus::Ready(None)), None),
        (
            Ok(ReadStatus::Ready(Some(Info {
                version: "owned".into(),
                db_loaded: false,
            }))),
            Some("still loading"),
        ),
        (
            Err("owned IPC failure".into()),
            Some("Everything status: owned IPC failure"),
        ),
        (Ok(ReadStatus::Cancelled), None),
    ] {
        let cancel = AtomicBool::new(false);
        let request = Request {
            root: &fixture.0,
            terms: &terms,
            cancel: &cancel,
        };
        let errors = request.run_using(
            || Ok(None),
            true,
            |_| {
                if matches!(&status, Ok(ReadStatus::Cancelled)) {
                    cancel.store(true, Ordering::Release);
                }
                status
            },
            |_, _, _, _| panic!("A missing/loading/failed/cancelled source must not be queried"),
            |_, _| panic!("No source produced candidates"),
        );
        match expected {
            Some(expected) => assert!(errors.message().unwrap().contains(expected)),
            None => assert!(errors.message().is_none()),
        }
    }
}

#[test]
fn cancellation_or_a_filled_candidate_budget_prevents_more_backend_dispatch() {
    let fixture = Fixture::new();
    let path = fixture.file("readable.txt");
    let terms = vec!["needle".into()];
    for filled in [false, true] {
        let cancel = AtomicBool::new(false);
        let request = Request {
            root: &fixture.0,
            terms: &terms,
            cancel: &cancel,
        };
        let errors = request.run_using(
            || Ok(Some(vec![path.clone()])),
            true,
            |_| panic!("Completed/cancelled work must not start more status IPC"),
            |_, _, _, _| panic!("Completed/cancelled work must not start another query"),
            |entries, _| {
                assert_eq!(entries[0].path, path);
                if !filled {
                    cancel.store(true, Ordering::Release);
                }
                !filled
            },
        );
        assert!(errors.message().is_none());
    }
}

#[test]
fn malformed_query_counts_do_not_become_successful_candidate_batches() {
    let fixture = Fixture::new();
    let terms = vec!["needle".into()];
    let cancel = AtomicBool::new(false);
    let request = Request {
        root: &fixture.0,
        terms: &terms,
        cancel: &cancel,
    };
    let errors = request.run_using(
        || Ok(None),
        true,
        |_| Ok(ready()),
        |_, _, _, _| {
            let QueryStatus::Ready(mut results) = reply(fixture.0.join("not-read.txt")) else {
                unreachable!()
            };
            results.total = 0;
            Ok(QueryStatus::Ready(results))
        },
        |_, _| panic!("Malformed replies must not expose candidate batches"),
    );
    assert!(
        errors
            .message()
            .unwrap()
            .contains("inconsistent result counts")
    );
}

#[test]
fn candidate_scope_rejects_parent_escapes_and_unrequested_link_descendants() {
    let fixture = Fixture::new();
    let root = fixture.0.join("scope");
    let outside = fixture.0.join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let path = fixture.file(r"scope\readable.txt");
    let other = fixture.file(r"outside\readable.txt");
    let terms = vec!["needle".into()];
    let cancel = AtomicBool::new(false);
    let request = Request {
        root: &root,
        terms: &terms,
        cancel: &cancel,
    };
    let mut errors = ReadErrors::default();
    assert!(request.current(&path, &mut errors).is_some());
    assert!(request.current(&other, &mut errors).is_none());
    assert!(
        request
            .current(&root.join(r"..\outside\readable.txt"), &mut errors)
            .is_none()
    );

    #[cfg(windows)]
    {
        use lucis_rover_platform::fs::links;

        let link = root.join("linked");
        let identity = links::create_junction(&outside, &link).unwrap();
        assert!(
            request
                .current(&link.join("readable.txt"), &mut errors)
                .is_none()
        );
        assert!(errors.message().unwrap().contains("folder link"));
        let explicit = Request {
            root: &link,
            terms: &terms,
            cancel: &cancel,
        };
        assert!(
            explicit
                .current(&link.join("readable.txt"), &mut errors)
                .is_some()
        );
        links::remove_link(&link, identity).unwrap();
    }
    assert_eq!(fs::read(other).unwrap(), b"needle in owned data");
}
