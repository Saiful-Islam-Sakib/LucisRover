//! Recursive name and content search, with bounded file reads and explicit traversal errors.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use lucis_rover_core::{entry::Entry, filter};
use regex::Regex;

/// Search in files' result limit when the settings don't say otherwise.
pub(crate) const DEFAULT_LIMIT: usize = 1_000;
const MAX_CONTENT_BYTES: u64 = 8 * 1024 * 1024;
/// Results get a matching line up to this many.
use crate::services::{
    content_candidates,
    documents::{self, Extracted, TextPolicy},
};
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
    /// The most results to find; 0 means no limit.
    pub limit: usize,
    /// The content test, when plain case-insensitive substring matching isn't enough.
    content_regex: Option<Regex>,
    /// The Windows Search index can answer this (it can't do regex or case-sensitive matches).
    index_ok: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SearchResult {
    pub path: PathBuf,
}

#[derive(Debug, Default)]
pub(crate) struct SearchReport {
    pub results: Vec<SearchResult>,
    pub error_count: usize,
    pub errors: Vec<String>,
    pub skipped_large: usize,
    pub skipped_binary: usize,
    pub truncated: bool,
    pub cancelled: bool,
    /// Results came from a native name index rather than a folder walk.
    pub indexed: bool,
    /// Why the index wasn't used, when it was wanted.
    pub note: Option<String>,
}

/// Why a search can't start; each names the part of the form to fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestError {
    NoCriteria,
    NoRoot,
    DateRange,
    SizeRange,
    Regex(String),
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoCriteria => f.write_str("Enter a name, some text, or choose a filter."),
            Self::NoRoot => f.write_str("Choose a folder to search."),
            Self::DateRange | Self::SizeRange => {
                f.write_str("The \"from\" value must be below the \"to\" value.")
            }
            Self::Regex(error) => write!(f, "Invalid regular expression: {error}"),
        }
    }
}

/// The regex crate's reason on one line: its syntax errors repeat the pattern with a caret
/// over several lines and end with "error: <reason>".
fn regex_reason(error: &regex::Error) -> String {
    let text = error.to_string();
    let last = text.lines().last().unwrap_or_default().trim();
    last.strip_prefix("error: ").unwrap_or(last).to_owned()
}

impl SearchRequest {
    pub fn new(o: SearchOptions) -> Result<Self, RequestError> {
        let filtered =
            o.kind != FileKind::Any || o.modified != (None, None) || o.size != (None, None);
        if o.name_pattern.trim().is_empty() && o.content_pattern.trim().is_empty() && !filtered {
            return Err(RequestError::NoCriteria);
        }
        if o.root.as_os_str().is_empty() {
            return Err(RequestError::NoRoot);
        }
        if matches!(o.modified, (Some(a), Some(b)) if a >= b) {
            return Err(RequestError::DateRange);
        }
        if matches!(o.size, (Some(a), Some(b)) if a >= b) {
            return Err(RequestError::SizeRange);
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
                    .map_err(|error| RequestError::Regex(regex_reason(&error)))?,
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
            limit: DEFAULT_LIMIT,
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

/// Optional accelerators; content queries use hints but verify files directly.
#[derive(Clone, Default)]
pub(crate) struct Engines {
    pub windows_search: bool,
    pub everything: bool,
    pub content: Option<std::sync::Arc<crate::content_svc::Shared>>,
    pub scopes: Option<super::search_scopes::Client>,
}

#[cfg(test)]
pub(crate) fn run_best(
    request: SearchRequest,
    engines: Engines,
    cancel: &AtomicBool,
) -> SearchReport {
    run_best_with(request, engines, cancel, &mut |_| {})
}

/// [`run_best`], telling `on_hit` about each result as it is found.
pub(crate) fn run_best_with(
    request: SearchRequest,
    engines: Engines,
    cancel: &AtomicBool,
    on_hit: &mut dyn FnMut(&Path),
) -> SearchReport {
    if !request.content_pattern.is_empty() {
        let (preferred, notes) = preferred_content_folders(&request, &engines, cancel);
        let mut report = run_with_priorities(request, cancel, &preferred, on_hit);
        report.note = notes
            .message()
            .map(|note| format!("{note}\nSearched the requested folder directly."));
        return report;
    }
    let none = std::collections::HashSet::new();
    if !engines.windows_search || !request.index_ok {
        return run_with_priorities(request, cancel, &none, on_hit);
    }
    match windows_index(&request, &engines, cancel, on_hit) {
        Ok(report) => report,
        Err(note) => {
            let mut report = run_with_priorities(request, cancel, &none, on_hit);
            report.note = Some(format!("{note}; searched the folder directly."));
            report
        }
    }
}

fn windows_index(
    request: &SearchRequest,
    engines: &Engines,
    cancel: &AtomicBool,
    on_hit: &mut dyn FnMut(&Path),
) -> Result<SearchReport, String> {
    let coverage = engines
        .scopes
        .as_ref()
        .ok_or(super::search_scopes::Error::Closed)
        .and_then(|scopes| scopes.check(&request.root, cancel));
    let note = match coverage {
        Ok(crate::winsearch::Coverage::Indexed) => None,
        Ok(crate::winsearch::Coverage::Stopped) => {
            Some("Windows Search service isn't running".into())
        }
        Ok(crate::winsearch::Coverage::NotIndexed) => Some("Folder isn't indexed".into()),
        Ok(crate::winsearch::Coverage::Cancelled) => {
            Some("Windows Search scope check was cancelled".into())
        }
        Err(error) => Some(error.to_string()),
    };
    if let Some(note) = note {
        return Err(note);
    }
    crate::winsearch::run(request, cancel, on_hit)
}

/// Hints change traversal order, not membership, matching, or proof of completeness.
fn preferred_content_folders(
    request: &SearchRequest,
    engines: &Engines,
    cancel: &AtomicBool,
) -> (std::collections::HashSet<PathBuf>, documents::ReadErrors) {
    let mut preferred = PreferredFolders::default();
    if cancel.load(Ordering::Acquire) || request.content_regex.is_some() {
        return (preferred.paths, documents::ReadErrors::default());
    }
    let terms = crate::content_svc::field_terms(&request.content_pattern);
    if terms.is_empty() {
        return (preferred.paths, documents::ReadErrors::default());
    }
    let source = content_candidates::Request {
        root: &request.root,
        terms: &terms,
        cancel,
    };
    let mut notes = source.run(
        engines.content.as_deref(),
        engines.everything,
        |entries, notes| preferred.collect(request, entries, notes, cancel),
    );
    if engines.windows_search
        && request.index_ok
        && !preferred.full
        && !cancel.load(Ordering::Acquire)
    {
        // Folder hints only: these rows aren't results.
        match windows_index(request, engines, cancel, &mut |_| {}) {
            Ok(report) => {
                if report.error_count != 0 {
                    notes.record(
                        &request.root,
                        format!(
                            "Windows Search couldn't read {} indexed rows",
                            report.error_count
                        ),
                    );
                }
                let entries = report
                    .results
                    .into_iter()
                    .filter_map(|result| source.current(&result.path, &mut notes))
                    .collect();
                preferred.collect(request, entries, &mut notes, cancel);
            }
            Err(error) => notes.record(&request.root, error),
        }
    }
    (preferred.paths, notes)
}

#[derive(Default)]
struct PreferredFolders {
    paths: std::collections::HashSet<PathBuf>,
    bytes: usize,
    full: bool,
}

impl PreferredFolders {
    fn collect(
        &mut self,
        request: &SearchRequest,
        entries: Vec<Entry>,
        notes: &mut documents::ReadErrors,
        cancel: &AtomicBool,
    ) -> bool {
        for entry in entries {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            if !accepts_entry(request, &entry) || !entry.path.starts_with(&request.root) {
                continue;
            }
            for folder in entry.path.ancestors().skip(1) {
                if folder == request.root || self.paths.contains(folder) {
                    break;
                }
                let bytes = folder.as_os_str().as_encoded_bytes().len();
                if self.paths.len() == 4_096 || bytes > (8 * 1024 * 1024) - self.bytes {
                    self.full = true;
                    notes.record(
                        &request.root,
                        "Folder-hint budget reached; the direct scan still checks the full scope",
                    );
                    return false;
                }
                self.bytes += bytes;
                self.paths.insert(folder.to_owned());
            }
        }
        true
    }
}

#[cfg(test)]
pub(crate) fn run(request: SearchRequest, cancel: &AtomicBool) -> SearchReport {
    run_with_priorities(
        request,
        cancel,
        &std::collections::HashSet::new(),
        &mut |_| {},
    )
}

fn run_with_priorities(
    request: SearchRequest,
    cancel: &AtomicBool,
    preferred: &std::collections::HashSet<PathBuf>,
    on_hit: &mut dyn FnMut(&Path),
) -> SearchReport {
    let mut report = SearchReport::default();
    let content_lower = request.content_pattern.to_lowercase();
    let mut pending = vec![request.root.clone()];
    let mut priority = Vec::new();
    while let Some(directory) = priority.pop().or_else(|| pending.pop()) {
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
            if item.is_dir
                && !item.is_link
                && (request.include_hidden || !(item.hidden || item.system))
            {
                if preferred.contains(&item.path) {
                    priority.push(item.path.clone());
                } else {
                    pending.push(item.path.clone());
                }
            }
            let Some(result) = inspect_entry(item, &request, &content_lower, cancel, &mut report)
            else {
                continue;
            };
            if request.limit != 0 && report.results.len() == request.limit {
                report.truncated = true;
                break;
            }
            on_hit(&result.path);
            report.results.push(result);
        }
        if report.truncated || report.cancelled {
            break;
        }
    }
    report
}

fn accepts_entry(request: &SearchRequest, entry: &Entry) -> bool {
    (request.include_hidden || !(entry.hidden || entry.system))
        && (request.name_pattern.is_empty()
            || filter::matches(&entry.sort_name, &request.name_pattern))
        && request.accepts(entry.is_dir, &entry.extension, entry.size, entry.modified)
}

fn inspect_entry(
    item: Entry,
    request: &SearchRequest,
    content_lower: &str,
    cancel: &AtomicBool,
    report: &mut SearchReport,
) -> Option<SearchResult> {
    if !accepts_entry(request, &item) {
        return None;
    }
    if !request.content_pattern.is_empty() {
        if item.is_dir || item.is_link {
            return None;
        }
        let document =
            match documents::read(&item.path, TextPolicy::Full(MAX_CONTENT_BYTES), cancel) {
                Ok(document) => document,
                Err(_) if cancel.load(Ordering::Relaxed) => {
                    report.cancelled = true;
                    return None;
                }
                Err(error) => {
                    record_error(report, &item.path, error);
                    return None;
                }
            };
        let size = Some(document.metadata.len());
        let modified = match document.metadata.modified() {
            Ok(modified) => Some(modified),
            Err(error) => {
                record_error(report, &item.path, error);
                None
            }
        };
        if !request.accepts(false, &item.extension, size, modified) {
            return None;
        }
        let text = match document.contents {
            Extracted::Text(text) => text,
            Extracted::TooLarge => {
                report.skipped_large += 1;
                return None;
            }
            Extracted::Binary => {
                report.skipped_binary += 1;
                return None;
            }
        };
        let found = request.content_regex.as_ref().map_or_else(
            || text.to_lowercase().contains(content_lower),
            |regex| regex.is_match(&text),
        );
        if !found {
            return None;
        }
    }
    Some(SearchResult { path: item.path })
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

    #[test]
    #[allow(clippy::invalid_regex)] // the error is the point
    fn a_regex_error_is_one_line() {
        let error = regex::Regex::new("(").unwrap_err();
        assert_eq!(regex_reason(&error), "unclosed group");
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                eprintln!("Couldn't clean owned search fixture: {error}");
            }
        }
    }

    #[test]
    fn the_walk_stops_at_the_limit_streams_each_hit_and_zero_means_all() {
        let temp = TempDir::new();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(temp.0.join(name), b"x").unwrap();
        }
        let search = |limit| {
            let mut request = SearchRequest::new(SearchOptions {
                root: temp.0.clone(),
                name_pattern: "*.txt".into(),
                ..Default::default()
            })
            .unwrap();
            request.limit = limit;
            let mut streamed = Vec::new();
            let report = run_best_with(
                request,
                Engines::default(),
                &AtomicBool::new(false),
                &mut |path| streamed.push(path.to_owned()),
            );
            let found: Vec<_> = report.results.iter().map(|r| r.path.clone()).collect();
            assert_eq!(streamed, found);
            (found.len(), report.truncated)
        };
        assert_eq!(search(2), (2, true));
        assert_eq!(search(0), (3, false));
        assert_eq!(search(3), (3, false));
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
