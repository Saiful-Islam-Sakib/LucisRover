//! Recursive name and content search, with bounded file reads and explicit traversal errors.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use lucis_rover_core::{entry::Entry, filter};
use regex::Regex;

const MAX_RESULTS: usize = 1_000;
const MAX_CONTENT_BYTES: u64 = 8 * 1024 * 1024;
/// Results get a matching line up to this many.
const SNIPPETS: usize = 100;
use crate::content_svc::SNIPPET_WIDTH;
use crate::services::documents::{self, Extracted, TextPolicy};
use lucis_rover_content::extract;
const MAX_REPORTED_ERRORS: usize = 12;

/// A group of file types for the File type filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum FileKind {
    #[default]
    Any,
    Folders,
    Documents,
    Images,
    Videos,
    Audio,
    Code,
    Archives,
    Programs,
}

impl FileKind {
    pub const ALL: [FileKind; 9] = [
        FileKind::Any,
        FileKind::Folders,
        FileKind::Documents,
        FileKind::Images,
        FileKind::Videos,
        FileKind::Audio,
        FileKind::Code,
        FileKind::Archives,
        FileKind::Programs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FileKind::Any => "Any",
            FileKind::Folders => "Folders",
            FileKind::Documents => "Documents",
            FileKind::Images => "Images",
            FileKind::Videos => "Videos",
            FileKind::Audio => "Audio",
            FileKind::Code => "Code",
            FileKind::Archives => "Archives",
            FileKind::Programs => "Programs",
        }
    }

    /// Lowercase extensions (without the dot); empty for Any and Folders.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            FileKind::Any | FileKind::Folders => &[],
            FileKind::Documents => &[
                "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv",
                "ppt", "pptx", "odp", "epub", "one", "xps",
            ],
            FileKind::Images => &[
                "png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "ico", "heic", "heif", "tif",
                "tiff", "avif", "raw", "cr2", "nef", "dng", "psd",
            ],
            FileKind::Videos => &[
                "mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v", "mpg", "mpeg", "flv", "3gp",
            ],
            FileKind::Audio => &[
                "mp3", "wav", "flac", "ogg", "m4a", "aac", "wma", "opus", "aiff", "mid",
            ],
            FileKind::Code => &[
                "rs", "c", "h", "cpp", "hpp", "cs", "js", "mjs", "ts", "tsx", "jsx", "py", "go",
                "java", "kt", "swift", "rb", "php", "lua", "json", "toml", "yaml", "yml", "xml",
                "html", "css", "scss", "sh", "ps1", "bat", "cmd", "sql", "ini", "cfg",
            ],
            FileKind::Archives => &[
                "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "bz2", "zst", "cab", "iso", "img",
            ],
            FileKind::Programs => &["exe", "msi", "msix", "appx", "msixbundle", "appxbundle"],
        }
    }

    fn accepts(self, is_dir: bool, ext: &str) -> bool {
        match self {
            FileKind::Any => true,
            FileKind::Folders => is_dir,
            k => !is_dir && k.extensions().iter().any(|e| e.eq_ignore_ascii_case(ext)),
        }
    }
}

/// Everything the search form asks for.
#[derive(Debug, Clone, Default)]
pub(crate) struct SearchOptions {
    pub root: PathBuf,
    pub name_pattern: String,
    pub content_pattern: String,
    pub regex: bool,
    pub match_case: bool,
    pub whole_word: bool,
    pub include_hidden: bool,
    pub kind: FileKind,
    /// Modified at or after / before.
    pub modified: (Option<SystemTime>, Option<SystemTime>),
    /// Size at least / below, in bytes (files only).
    pub size: (Option<u64>, Option<u64>),
}

#[derive(Clone)]
pub(crate) struct SearchRequest {
    pub root: PathBuf,
    pub name_pattern: String,
    pub content_pattern: String,
    pub include_hidden: bool,
    pub kind: FileKind,
    pub modified: (Option<SystemTime>, Option<SystemTime>),
    pub size: (Option<u64>, Option<u64>),
    /// The content test, when plain case-insensitive substring matching isn't enough.
    content_regex: Option<Regex>,
    /// The Windows Search index can answer this (it can't do regex or case-sensitive matches).
    index_ok: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchResult {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// The matching line, for contents searches.
    pub snippet: Option<String>,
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
    pub fn new(o: SearchOptions) -> Result<Self, String> {
        let filtered =
            o.kind != FileKind::Any || o.modified != (None, None) || o.size != (None, None);
        if o.name_pattern.trim().is_empty() && o.content_pattern.trim().is_empty() && !filtered {
            return Err("Enter a name, some text, or choose a filter.".into());
        }
        if o.root.as_os_str().is_empty() {
            return Err("Choose a folder to search.".into());
        }
        if matches!(o.modified, (Some(a), Some(b)) if a >= b)
            || matches!(o.size, (Some(a), Some(b)) if a >= b)
        {
            return Err("The \"from\" value must be below the \"to\" value.".into());
        }
        let content = o.content_pattern.trim();
        let content_regex = if !content.is_empty() && (o.regex || o.match_case || o.whole_word) {
            let body = if o.regex {
                content.to_owned()
            } else {
                regex::escape(content)
            };
            let body = if o.whole_word {
                format!(r"\b(?:{body})\b")
            } else {
                body
            };
            Some(
                regex::RegexBuilder::new(&body)
                    .case_insensitive(!o.match_case)
                    .dot_matches_new_line(true)
                    .build()
                    .map_err(|error| format!("Invalid regular expression: {error}"))?,
            )
        } else {
            None
        };
        Ok(Self {
            root: o.root,
            name_pattern: o.name_pattern.trim().to_lowercase(),
            content_pattern: content.to_owned(),
            include_hidden: o.include_hidden,
            kind: o.kind,
            modified: o.modified,
            size: o.size,
            content_regex,
            index_ok: !o.regex && !o.match_case,
        })
    }

    /// Type, date and size filters.
    pub(crate) fn accepts(
        &self,
        is_dir: bool,
        ext: &str,
        size: Option<u64>,
        modified: Option<SystemTime>,
    ) -> bool {
        if !self.kind.accepts(is_dir, ext) {
            return false;
        }
        if self.size != (None, None) {
            let Some(s) = size.filter(|_| !is_dir) else {
                return false;
            };
            if self.size.0.is_some_and(|lo| s < lo) || self.size.1.is_some_and(|hi| s >= hi) {
                return false;
            }
        }
        if self.modified != (None, None) {
            let Some(m) = modified else {
                return false;
            };
            if self.modified.0.is_some_and(|lo| m < lo) || self.modified.1.is_some_and(|hi| m >= hi)
            {
                return false;
            }
        }
        true
    }
}

/// Uses the Windows Search index when allowed and the folder is indexed (regex content search
/// always walks, since the index can't evaluate it); otherwise searches recursively.
/// The indexes a search may use.
#[derive(Clone, Default)]
pub(crate) struct Engines {
    pub windows_search: bool,
    pub everything: bool,
    pub content: Option<std::sync::Arc<crate::content_svc::Shared>>,
    pub scopes: Option<super::search_scopes::Client>,
}

pub(crate) fn run_best(
    request: SearchRequest,
    engines: Engines,
    cancel: &AtomicBool,
) -> SearchReport {
    match from_content_indexes(&request, &engines, cancel) {
        Ok(Some(report)) => return report,
        Err(error) => {
            let mut report = run(request, cancel);
            report.note = Some(format!("{error}; searched the folder directly."));
            return report;
        }
        Ok(None) => {}
    }
    let use_index = engines.windows_search;
    if !use_index || !request.index_ok {
        return run(request, cancel);
    }
    let coverage = engines
        .scopes
        .as_ref()
        .ok_or(super::search_scopes::Error::Closed)
        .and_then(|scopes| scopes.check(&request.root, cancel));
    let note = match coverage {
        Ok(crate::winsearch::Coverage::Indexed) => None,
        Ok(crate::winsearch::Coverage::Stopped) => {
            Some("Windows Search service isn't running; searched the folder directly.".into())
        }
        Ok(crate::winsearch::Coverage::NotIndexed) => {
            Some("Folder isn't indexed; searched it directly.".into())
        }
        Ok(crate::winsearch::Coverage::Cancelled) => {
            Some("Windows Search scope check was cancelled; searched the folder directly.".into())
        }
        Err(error) => Some(format!("{error}; searched the folder directly.")),
    };
    if let Some(note) = note {
        let mut report = run(request, cancel);
        report.note = Some(note);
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

/// A contents search answered by our content index and/or Everything, when they cover the
/// folder (plain text only: regex, match case and whole words need the walk).
fn from_content_indexes(
    request: &SearchRequest,
    engines: &Engines,
    cancel: &AtomicBool,
) -> Result<Option<SearchReport>, String> {
    if request.content_pattern.is_empty() || request.content_regex.is_some() {
        return Ok(None);
    }
    let terms = crate::content_svc::field_terms(&request.content_pattern);
    if terms.is_empty() {
        return Ok(None);
    }
    let mut report = SearchReport {
        results: Vec::new(),
        error_count: 0,
        errors: Vec::new(),
        skipped_large: 0,
        skipped_binary: 0,
        truncated: false,
        cancelled: false,
        indexed: true,
        note: None,
    };
    let mut seen = std::collections::HashSet::new();
    let mut keep = |e: Entry, report: &mut SearchReport| {
        if (!request.include_hidden && (e.hidden || e.system))
            || e.is_dir
            || (!request.name_pattern.is_empty()
                && !filter::matches(&e.sort_name, &request.name_pattern))
            || !request.accepts(e.is_dir, &e.extension, e.size, e.modified)
            || !seen.insert(e.path.to_string_lossy().to_lowercase())
        {
            return;
        }
        if report.results.len() == MAX_RESULTS {
            report.truncated = true;
            return;
        }
        report.results.push(SearchResult {
            path: e.path,
            is_dir: false,
            size: e.size,
            snippet: None,
        });
    };
    let mut used = Vec::new();
    if let Some(ix) = &engines.content
        && ix.covers(&request.root)?
        && ix.ready()
        && let Some(searcher) = ix.searcher()?
    {
        let scope = crate::index_svc::index_path(&request.root);
        let index_terms = crate::content_svc::index_terms(&terms);
        for p in searcher.search(&index_terms, Some(&scope), 20_000, cancel)? {
            if let Ok(e) = Entry::from_path(Path::new(&p)) {
                keep(e, &mut report);
            }
        }
        used.push("the content index");
    }
    if engines.everything && crate::everything::info().is_some_and(|i| i.db_loaded) {
        let mut q = crate::everything::scope(&request.root);
        for t in &terms {
            if t.contains(char::is_whitespace) {
                q.push_str(&format!(" content:\"{t}\""));
            } else {
                q.push_str(&format!(" content:{t}"));
            }
        }
        if let Ok(r) = crate::everything::query(&q, 0, 20_000) {
            report.truncated |= r.total > r.hits.len();
            for h in r.hits {
                keep(h.entry(), &mut report);
            }
            used.push("Everything");
        }
    }
    if used.is_empty() {
        return Ok(None);
    }
    if cancel.load(Ordering::Relaxed) {
        report.cancelled = true;
    }
    report.note = Some(format!("Answered by {}.", used.join(" and ")));
    for index in 0..report.results.len().min(SNIPPETS) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let path = report.results[index].path.clone();
        match documents::read(&path, TextPolicy::Document, cancel) {
            Ok(document) => {
                report.results[index].snippet = document
                    .contents
                    .into_text()
                    .and_then(|text| extract::snippet(&text, &terms, SNIPPET_WIDTH));
            }
            Err(_) if cancel.load(Ordering::Relaxed) => {
                report.cancelled = true;
                break;
            }
            Err(error) => record_error(&mut report, &path, error),
        }
    }
    Ok(Some(report))
}

/// The line around byte `at` of `text`, trimmed to a snippet's width.
fn line_at(text: &str, at: usize) -> String {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = text[start..end].trim();
    if line.chars().count() <= SNIPPET_WIDTH {
        return line.to_owned();
    }
    let lead = text[start..at].trim_start().chars().count();
    let skip = lead.saturating_sub(SNIPPET_WIDTH / 3);
    let mut s: String = line.chars().skip(skip).take(SNIPPET_WIDTH).collect();
    if skip > 0 {
        s.insert(0, '…');
    }
    s.push('…');
    s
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
            if !request.accepts(item.is_dir, &item.extension, item.size, item.modified) {
                continue;
            }
            let mut snippet = None;
            let mut size = item.size;
            if !request.content_pattern.is_empty() {
                if item.is_dir || item.is_link {
                    continue;
                }
                let document = match documents::read(
                    &item.path,
                    TextPolicy::Full(MAX_CONTENT_BYTES),
                    cancel,
                ) {
                    Ok(document) => document,
                    Err(_) if cancel.load(Ordering::Relaxed) => {
                        report.cancelled = true;
                        break;
                    }
                    Err(error) => {
                        record_error(&mut report, &item.path, error);
                        continue;
                    }
                };
                size = Some(document.metadata.len());
                let text = match document.contents {
                    Extracted::Text(text) => text,
                    Extracted::TooLarge => {
                        report.skipped_large += 1;
                        continue;
                    }
                    Extracted::Binary => {
                        report.skipped_binary += 1;
                        continue;
                    }
                };
                let at = request.content_regex.as_ref().map_or_else(
                    || text.to_lowercase().find(&content_lower),
                    |r| r.find(&text).map(|m| m.start()),
                );
                let Some(at) = at else {
                    continue;
                };
                if report.results.len() < SNIPPETS {
                    snippet = if request.content_regex.is_none() {
                        extract::snippet(
                            &text,
                            std::slice::from_ref(&request.content_pattern),
                            SNIPPET_WIDTH,
                        )
                    } else {
                        Some(line_at(&text, at))
                    };
                }
            }
            if report.results.len() == MAX_RESULTS {
                report.truncated = true;
                break;
            }
            report.results.push(SearchResult {
                path: item.path,
                is_dir: item.is_dir,
                size,
                snippet,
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
                "lucis-rover-search-{}-{}",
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
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                eprintln!("Couldn't clean owned search fixture: {error}");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_content_file_reads_do_not_search_the_trimmed_alias() {
        let temp = TempDir::new();
        let literal = temp.0.join("notes.rs. ");
        let alias = temp.0.join("notes.rs");
        fs::write(&alias, b"unrelated alias").unwrap();
        lucis_rover_ops::osfs::write(&literal, b"needle in literal file").unwrap();
        let request = SearchRequest::new(SearchOptions {
            root: temp.0.clone(),
            content_pattern: "needle".into(),
            ..Default::default()
        })
        .unwrap();
        let report = run(request, &AtomicBool::new(false));
        assert_eq!(report.error_count, 0, "{report:?}");
        assert_eq!(report.results.len(), 1, "{report:?}");
        assert_eq!(report.results[0].path, literal);
        assert_eq!(
            report.results[0].snippet.as_deref(),
            Some("needle in literal file")
        );
        assert_eq!(fs::read(alias).unwrap(), b"unrelated alias");
    }

    #[cfg(windows)]
    #[test]
    fn native_content_folder_reads_do_not_search_the_trimmed_alias() {
        let temp = TempDir::new();
        let literal = temp.0.join("source. ");
        let alias = temp.0.join("source");
        lucis_rover_ops::osfs::create_dir(&literal).unwrap();
        fs::create_dir(&alias).unwrap();
        fs::write(alias.join("notes.rs"), b"unrelated alias").unwrap();
        let expected = literal.join("notes.rs");
        lucis_rover_ops::osfs::write(&expected, b"needle in literal folder").unwrap();
        let request = SearchRequest::new(SearchOptions {
            root: literal,
            content_pattern: "needle".into(),
            ..Default::default()
        })
        .unwrap();
        let report = run(request, &AtomicBool::new(false));
        assert_eq!(report.error_count, 0, "{report:?}");
        assert_eq!(report.results.len(), 1, "{report:?}");
        assert_eq!(report.results[0].path, expected);
        assert_eq!(
            fs::read(alias.join("notes.rs")).unwrap(),
            b"unrelated alias"
        );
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
        let request = SearchRequest::new(SearchOptions {
            root: temp.0.clone(),
            name_pattern: "*.rs".into(),
            content_pattern: "println!\\(\"hello\"\\)".into(),
            regex: true,
            ..Default::default()
        })
        .unwrap();
        let report = run(request, &AtomicBool::new(false));
        assert_eq!(report.results.len(), 1);
        assert!(report.results[0].path.ends_with("main.rs"));
        assert_eq!(report.error_count, 0);
    }

    #[test]
    fn rejects_empty_queries_and_invalid_regexes() {
        let temp = TempDir::new();
        let o = |name: &str, content: &str, regex| SearchOptions {
            root: temp.0.clone(),
            name_pattern: name.into(),
            content_pattern: content.into(),
            regex,
            ..Default::default()
        };
        assert!(SearchRequest::new(o(" ", "", false)).is_err());
        assert!(SearchRequest::new(o("", "(", true)).is_err());
        assert!(
            SearchRequest::new(SearchOptions {
                kind: FileKind::Images,
                ..o("", "", false)
            })
            .is_ok()
        );
    }

    #[test]
    fn whole_word_match_case_and_filters() {
        let temp = TempDir::new();
        fs::write(temp.0.join("a.txt"), "Hello world").unwrap();
        fs::write(temp.0.join("b.txt"), "helloworld").unwrap();
        fs::write(temp.0.join("c.md"), "hello there, a longer file").unwrap();
        fs::write(temp.0.join("pic.png"), "x").unwrap();
        let run_with = |o: SearchOptions| {
            let mut names: Vec<String> =
                run(SearchRequest::new(o).unwrap(), &AtomicBool::new(false))
                    .results
                    .into_iter()
                    .map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect();
            names.sort();
            names
        };
        let base = SearchOptions {
            root: temp.0.clone(),
            content_pattern: "hello".into(),
            ..Default::default()
        };
        assert_eq!(run_with(base.clone()), ["a.txt", "b.txt", "c.md"]);
        let whole = SearchOptions {
            whole_word: true,
            ..base.clone()
        };
        assert_eq!(run_with(whole), ["a.txt", "c.md"]);
        let case = SearchOptions {
            match_case: true,
            content_pattern: "Hello".into(),
            ..base.clone()
        };
        assert_eq!(run_with(case), ["a.txt"]);
        let docs = SearchOptions {
            kind: FileKind::Documents,
            size: (Some(12), None),
            ..base.clone()
        };
        assert_eq!(run_with(docs), ["c.md"]);
        let images = SearchOptions {
            content_pattern: String::new(),
            kind: FileKind::Images,
            ..base.clone()
        };
        assert_eq!(run_with(images), ["pic.png"]);
        let future = SearchOptions {
            modified: (
                Some(SystemTime::now() + std::time::Duration::from_secs(3600)),
                None,
            ),
            ..base
        };
        assert!(run_with(future).is_empty());
    }
}
