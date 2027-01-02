use super::*;
use crate::search::SearchOptions;
use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

fn request(name: &str, content: &str) -> SearchRequest {
    SearchRequest::new(SearchOptions {
        root: r"C:\Users\it's".into(),
        name_pattern: name.into(),
        content_pattern: content.into(),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn adds_type_size_and_date_filters() {
    let req = SearchRequest::new(SearchOptions {
        root: r"C:\x".into(),
        kind: crate::search::FileKind::Archives,
        size: (Some(1024), Some(2048)),
        modified: (Some(std::time::SystemTime::UNIX_EPOCH), None),
        ..Default::default()
    })
    .unwrap();
    let sql = build_sql(&req);
    assert!(
        sql.contains("System.FileExtension IN ('.zip','.7z'"),
        "{sql}"
    );
    assert!(
        sql.contains("System.Size >= 1024 AND System.Size < 2048"),
        "{sql}"
    );
    assert!(
        sql.contains("System.DateModified >= '1970-01-01 00:00:00'"),
        "{sql}"
    );
}

#[test]
fn builds_escaped_queries() {
    let sql = build_sql(&request("*.rs", ""));
    assert!(sql.contains("SCOPE='file:C:/Users/it''s/'"), "{sql}");
    assert!(sql.contains("System.FileName LIKE '%.rs'"), "{sql}");
    assert!(!sql.contains("CONTAINS"));
    let sql = build_sql(&request("50%_off", "say \"hi\" o'k"));
    assert!(sql.contains("LIKE '%50[%][_]off%'"), "{sql}");
    assert!(
        sql.contains("CONTAINS(System.Search.Contents, '\"say hi o''k\"')"),
        "{sql}"
    );
}

#[test]
fn projection_keeps_filters_diagnostic_order_and_native_flags() {
    let mut request = request("*.txt", "");
    request.size = (Some(10), Some(100));
    let report = run_query(
        &request,
        &AtomicBool::new(false),
        &mut |_| {},
        |_, _, sink, _| {
            sink.error("before rows".into());
            for (path, attrs, size) in [
                (r"C:\owned\hidden.txt", FILE_ATTRIBUTE_HIDDEN, 42),
                (r"C:\owned\small.txt", 0x20, 5),
                (r"C:\owned\code.rs", 0x20, 42),
                (r"C:\owned\folder.txt", FILE_ATTRIBUTE_DIRECTORY, 42),
                (r"C:\owned\right.txt", 0x20, 42),
            ] {
                assert!(
                    sink.hit(Hit {
                        path: path.into(),
                        attrs,
                        size: Some(size)
                    })
                    .is_continue()
                );
            }
            for i in 0..MAX_REPORTED_ERRORS {
                sink.error(format!("after row {i}"));
            }
            Ok(QueryReport {
                cancelled: true,
                truncated: true,
            })
        },
    )
    .unwrap();
    assert!(report.indexed && report.cancelled && report.truncated);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, Path::new(r"C:\owned\right.txt"));
    assert_eq!(report.error_count, MAX_REPORTED_ERRORS + 1);
    assert_eq!(report.errors.len(), MAX_REPORTED_ERRORS);
    assert_eq!(report.errors[0], "before rows");
    assert_eq!(report.errors[1], "after row 0");
    assert_eq!(report.errors.last().unwrap(), "after row 10");
}

#[test]
fn projection_stops_at_the_existing_matching_result_limit() {
    let report = run_query(
        &request("*", ""),
        &AtomicBool::new(false),
        &mut |_| {},
        |_, _, sink, _| {
            for _ in 0..=crate::search::DEFAULT_LIMIT {
                if sink
                    .hit(Hit {
                        path: r"C:\owned\file.txt".into(),
                        attrs: 0x20,
                        size: Some(42),
                    })
                    .is_break()
                {
                    return Ok(QueryReport {
                        truncated: true,
                        ..Default::default()
                    });
                }
            }
            panic!("The projection did not stop the native consumer");
        },
    )
    .unwrap();
    assert!(report.truncated);
    assert_eq!(report.results.len(), crate::search::DEFAULT_LIMIT);
}

#[test]
fn the_limit_sets_the_rows_read_and_each_result_is_streamed() {
    let mut request = request("*", "");
    request.limit = 3;
    assert!(build_sql(&request).starts_with("SELECT TOP 6 "));
    let mut streamed = Vec::new();
    let report = run_query(
        &request,
        &AtomicBool::new(false),
        &mut |path| streamed.push(path.to_owned()),
        |_, rows, sink, _| {
            assert_eq!(rows, 6);
            for i in 0..rows {
                let hit = Hit {
                    path: format!(r"C:\owned\{i}.txt").into(),
                    attrs: 0x20,
                    size: Some(1),
                };
                if sink.hit(hit).is_break() {
                    return Ok(QueryReport {
                        truncated: true,
                        ..Default::default()
                    });
                }
            }
            Ok(QueryReport::default())
        },
    )
    .unwrap();
    assert!(report.truncated);
    assert_eq!(report.results.len(), 3);
    assert_eq!(
        streamed,
        report
            .results
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>()
    );

    // No limit: no TOP, and every row is read.
    request.limit = 0;
    assert!(build_sql(&request).starts_with("SELECT System.ItemPathDisplay"));
    let report = run_query(
        &request,
        &AtomicBool::new(false),
        &mut |_| {},
        |_, rows, sink, _| {
            assert_eq!(rows, 0);
            for i in 0..5_000 {
                let path = format!(r"C:\owned\{i}.txt").into();
                assert!(
                    sink.hit(Hit {
                        path,
                        attrs: 0x20,
                        size: Some(1)
                    })
                    .is_continue()
                );
            }
            Ok(QueryReport::default())
        },
    )
    .unwrap();
    assert!(!report.truncated);
    assert_eq!(report.results.len(), 5_000);
}

struct Files {
    root: PathBuf,
    paths: Vec<PathBuf>,
}

impl Files {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-winsearch-rows-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        Self {
            root,
            paths: Vec::new(),
        }
    }

    fn write(&mut self, name: &str, data: &[u8], modified: SystemTime) -> PathBuf {
        let path = self.root.join(name);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lucis_rover_platform::fs::os_path(&path))
            .unwrap();
        self.paths.push(path.clone());
        use std::io::Write;
        (&file).write_all(data).unwrap();
        file.set_modified(modified).unwrap();
        path
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for path in &self.paths {
            if let Err(error) = std::fs::remove_file(lucis_rover_platform::fs::os_path(path)) {
                eprintln!("Couldn't clean owned fixture {}: {error}", path.display());
            }
        }
        if let Err(error) = std::fs::remove_dir(&self.root) {
            eprintln!(
                "Couldn't clean owned fixture {}: {error}",
                self.root.display()
            );
        }
    }
}

#[test]
fn date_filters_read_literal_native_files_and_report_missing_metadata() {
    let mut files = Files::new();
    let earlier = SystemTime::UNIX_EPOCH + Duration::from_secs(3_600);
    let later = earlier + Duration::from_secs(3_600);
    let literal = files.write("date.txt. ", b"literal bytes", later);
    let alias = files.write("date.txt", b"ordinary alias", earlier);
    let missing = files.root.join("missing.txt");
    let mut request = request("*", "");
    request.modified = (Some(later), Some(later + Duration::from_secs(1)));
    let report = run_query(
        &request,
        &AtomicBool::new(false),
        &mut |_| {},
        |_, _, sink, _| {
            sink.error("before metadata".into());
            for path in [&literal, &missing, &alias] {
                assert!(
                    sink.hit(Hit {
                        path: path.clone(),
                        attrs: 0x20,
                        size: Some(42)
                    })
                    .is_continue()
                );
            }
            for i in 0..MAX_REPORTED_ERRORS {
                sink.error(format!("after metadata {i}"));
            }
            Ok(QueryReport::default())
        },
    )
    .unwrap();
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, literal);
    assert_eq!(report.error_count, MAX_REPORTED_ERRORS + 2);
    assert_eq!(report.errors.len(), MAX_REPORTED_ERRORS);
    assert_eq!(report.errors[0], "before metadata");
    assert!(report.errors[1].contains("missing.txt"));
    assert_eq!(report.errors[2], "after metadata 0");
    assert_eq!(report.errors.last().unwrap(), "after metadata 9");
    assert_eq!(
        std::fs::read(lucis_rover_platform::fs::os_path(&literal)).unwrap(),
        b"literal bytes"
    );
    assert_eq!(std::fs::read(alias).unwrap(), b"ordinary alias");
    let root = files.root.clone();
    drop(files);
    assert!(!root.try_exists().unwrap());
}

/// Needs Windows Search and an explicitly supplied, nonempty indexed fixture folder.
#[test]
#[ignore]
fn queries_the_live_index() {
    let root = std::env::var_os("LUCIS_ROVER_WINDOWS_SEARCH_TEST_ROOT")
        .map(PathBuf::from)
        .expect("Set LUCIS_ROVER_WINDOWS_SEARCH_TEST_ROOT to an owned indexed fixture folder");
    assert_eq!(
        coverage(&root, &CancelToken::default()).unwrap(),
        Coverage::Indexed
    );
    let req = SearchRequest::new(SearchOptions {
        root,
        name_pattern: "*".into(),
        ..Default::default()
    })
    .unwrap();
    let report = run(&req, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(!report.results.is_empty());
}
