//! Recursive name and content search, with bounded file reads and explicit traversal errors.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use myproject_core::{entry::Entry, filter};
use regex::Regex;

const MAX_RESULTS: usize = 1_000;
const MAX_CONTENT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_REPORTED_ERRORS: usize = 12;

#[derive(Clone)]
pub(crate) struct SearchRequest {
    pub root: PathBuf,
    pub name_pattern: String,
    pub content_pattern: String,
    pub include_hidden: bool,
    content_regex: Option<Regex>,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchResult {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Debug)]
pub(crate) struct SearchReport {
    pub results: Vec<SearchResult>,
    pub error_count: usize,
    pub errors: Vec<String>,
    pub skipped_large: usize,
    pub skipped_binary: usize,
    pub truncated: bool,
    pub cancelled: bool,
    /// Results came from the Windows Search index rather than a folder walk.
    pub indexed: bool,
    /// Why the index wasn't used, when it was wanted.
    pub note: Option<String>,
}

impl SearchRequest {
    pub fn new(
        root: PathBuf,
        name_pattern: String,
        content_pattern: String,
        use_regex: bool,
        include_hidden: bool,
    ) -> Result<Self, String> {
        if name_pattern.trim().is_empty() && content_pattern.trim().is_empty() {
            return Err("Enter a name pattern or content to search for.".into());
        }
        if root.as_os_str().is_empty() {
            return Err("Choose a folder to search.".into());
        }
        let content_regex = if use_regex && !content_pattern.is_empty() {
            Some(
                regex::RegexBuilder::new(&content_pattern)
                    .case_insensitive(true)
                    .dot_matches_new_line(true)
                    .build()
                    .map_err(|error| format!("Invalid content regular expression: {error}"))?,
            )
        } else {
            None
        };
        Ok(Self {
            root,
            name_pattern: name_pattern.trim().to_lowercase(),
            content_pattern,
            include_hidden,
            content_regex,
        })
    }
}

/// Uses the Windows Search index when allowed and the folder is indexed (regex content search
/// always walks, since the index can't evaluate it); otherwise searches recursively.
pub(crate) fn run_best(
    request: SearchRequest,
    use_index: bool,
    cancel: &AtomicBool,
) -> SearchReport {
    if !use_index || request.content_regex.is_some() {
        return run(request, cancel);
    }
    if !crate::winsearch::service_running() {
        let mut report = run(request, cancel);
        report.note =
            Some("Windows Search service isn't running; searched the folder directly.".into());
        return report;
    }
    if !crate::winsearch::is_indexed(&request.root) {
        let mut report = run(request, cancel);
        report.note = Some("Folder isn't indexed; searched it directly.".into());
        return report;
    }
    match crate::winsearch::run(&request, cancel) {
        Ok(report) => report,
        Err(error) => {
            let mut report = run(request, cancel);
            report.note = Some(format!("{error}; searched the folder directly."));
            report
        }
    }
}

pub(crate) fn run(request: SearchRequest, cancel: &AtomicBool) -> SearchReport {
    let mut report = SearchReport {
        results: Vec::new(),
        error_count: 0,
        errors: Vec::new(),
        skipped_large: 0,
        skipped_binary: 0,
        truncated: false,
        cancelled: false,
        indexed: false,
        note: None,
    };
    let content_lower = request.content_pattern.to_lowercase();
    let mut pending = vec![request.root.clone()];
    while let Some(directory) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                record_error(&mut report, &directory, error);
                continue;
            }
        };
        for entry in entries {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    record_error(&mut report, &directory, error);
                    continue;
                }
            };
            let item = match Entry::from_dir_entry(&entry) {
                Ok(item) => item,
                Err(error) => {
                    record_error(&mut report, &entry.path(), error);
                    continue;
                }
            };
            if !request.include_hidden && (item.hidden || item.system) {
                continue;
            }
            if item.is_dir && !item.is_link {
                pending.push(item.path.clone());
            }
            if !request.name_pattern.is_empty()
                && !filter::matches(&item.sort_name, &request.name_pattern)
            {
                continue;
            }
            if !request.content_pattern.is_empty() {
                if item.is_dir || item.is_link {
                    continue;
                }
                let Some(size) = item.size else {
                    continue;
                };
                if size > MAX_CONTENT_BYTES {
                    report.skipped_large += 1;
                    continue;
                }
                let mut bytes = Vec::with_capacity(size as usize);
                let read = fs::File::open(&item.path)
                    .and_then(|file| file.take(MAX_CONTENT_BYTES + 1).read_to_end(&mut bytes));
                if let Err(error) = read {
                    record_error(&mut report, &item.path, error);
                    continue;
                }
                if bytes.len() as u64 > MAX_CONTENT_BYTES {
                    report.skipped_large += 1;
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    report.skipped_binary += 1;
                    continue;
                };
                let matches = request.content_regex.as_ref().map_or_else(
                    || text.to_lowercase().contains(&content_lower),
                    |r| r.is_match(text),
                );
                if !matches {
                    continue;
                }
            }
            if report.results.len() == MAX_RESULTS {
                report.truncated = true;
                break;
            }
            report.results.push(SearchResult {
                path: item.path,
                is_dir: item.is_dir,
                size: item.size,
            });
        }
        if report.truncated || report.cancelled {
            break;
        }
    }
    report
}

fn record_error(report: &mut SearchReport, path: &Path, error: std::io::Error) {
    report.error_count += 1;
    if report.errors.len() < MAX_REPORTED_ERRORS {
        report.errors.push(format!("{}: {error}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "myproject-search-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn searches_recursively_by_glob_and_content_regex() {
        let temp = TempDir::new();
        fs::create_dir(temp.0.join("src")).unwrap();
        fs::write(
            temp.0.join("src/main.rs"),
            "fn main() { println!(\"hello\"); }",
        )
        .unwrap();
        fs::write(temp.0.join("readme.txt"), "nothing relevant").unwrap();
        let request = SearchRequest::new(
            temp.0.clone(),
            "*.rs".into(),
            "println!\\(\"hello\"\\)".into(),
            true,
            false,
        )
        .unwrap();
        let report = run(request, &AtomicBool::new(false));
        assert_eq!(report.results.len(), 1);
        assert!(report.results[0].path.ends_with("main.rs"));
        assert_eq!(report.error_count, 0);
    }

    #[test]
    fn rejects_empty_queries_and_invalid_regexes() {
        let temp = TempDir::new();
        assert!(SearchRequest::new(temp.0.clone(), " ".into(), "".into(), false, false).is_err());
        assert!(SearchRequest::new(temp.0.clone(), "".into(), "(".into(), true, false).is_err());
    }
}
