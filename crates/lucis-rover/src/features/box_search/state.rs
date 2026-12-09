//! Feature state and non-rendering logic.

use crate::services::documents::{self, TextPolicy};
use lucis_rover_core::{
    entry::Entry,
    pane::Pane,
    tasks::{self, CancelToken, Task, TaskError, Wake},
};
use lucis_rover_index::{
    query::{Item, Query},
    store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, Index, UNKNOWN_SIZE, Visibility},
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

/// More results than this are cut off (the list stays fast; refine the query to narrow down).
pub(crate) const MAX_RESULTS: usize = 20_000;

const QUEUED_SNAPSHOTS: usize = 2;

/// Wait this long after the last keystroke before searching.
pub(super) const DEBOUNCE: Duration = Duration::from_millis(120);

/// A walking search reports what it has found this often.
pub(super) const PARTIAL_EVERY: Duration = Duration::from_millis(300);

/// Query syntax shown in the search box's help tooltip.
pub(crate) const SYNTAX: &[(&str, &str)] = &[
    ("report draft", "Both words (AND)"),
    ("jpg | png", "Either (OR)"),
    ("!temp", "Exclude (NOT)"),
    ("<a | b> c", "Grouping"),
    ("\"two words\"", "Exact phrase"),
    ("*.rs   ?.txt", "Wildcards match the whole name"),
    ("src\\*.rs", "A \\ matches the path"),
    ("ext:pdf;docx", "By extension"),
    (
        "size:>10mb   size:1mb..5mb",
        "By size (also empty, tiny, large, huge)",
    ),
    (
        "dm:today   dm:lastweek   dm:2024",
        "Date modified (dc: created)",
    ),
    ("file:   folder:", "Only files / only folders"),
    ("tag:red   tag:\"Project X\"", "Tagged items anywhere"),
    (
        "content:budget   content:\"next steps\"",
        "Text inside files (Office, PDF, text)",
    ),
    ("case:   wfn:   regex:", "Match case / whole name / regex"),
];

#[derive(Clone, PartialEq)]
pub(super) struct Key {
    pub(super) text: String,
    pub(super) folder: PathBuf,
    pub(super) hidden: bool,
    pub(super) protected: bool,
    /// Index epoch and change counter: results are refreshed when the index changes.
    pub(super) epoch: u64,
    pub(super) changes: u64,
    /// Tag edits refresh `tag:` searches.
    pub(super) tags: u64,
    /// Content index commits refresh `content:` searches.
    pub(super) content: u64,
}

/// One tab's search box.
#[derive(Default)]
pub(crate) struct BoxSearch {
    pub text: String,
    pub(super) edited: Option<Instant>,
    pub(super) sent: Option<Key>,
    request: Option<Request>,
    listing_generation: u64,
    pub busy: bool,
    pub status: Option<Status>,
    /// The `content:` terms of the shown results (for matching-line snippets).
    pub content_terms: Vec<String>,
    /// Name of the saved search (virtual folder) this tab shows.
    pub label: Option<String>,
}

/// What the status bar says about the shown results.
#[derive(Clone, Debug)]
pub(crate) struct Status {
    pub count: usize,
    pub total: usize,
    pub elapsed: Duration,
    pub indexed: bool,
    pub error: Option<String>,
}

pub(crate) struct Found {
    pub entries: Vec<Entry>,
    pub total: usize,
    pub elapsed: Duration,
    pub indexed: bool,
    /// More results may follow (a walking search still running).
    pub partial: bool,
}

struct Request {
    // Cancel before disconnecting a potentially backpressured snapshot producer.
    task: Task<Result<(), String>>,
    rx: Receiver<Found>,
    name: &'static str,
    final_seen: bool,
}

impl BoxSearch {
    pub fn edited(&mut self) {
        self.edited = Some(Instant::now());
        self.label = None;
    }

    /// Searches right away (Enter) instead of waiting for the typing pause.
    pub fn now(&mut self) {
        self.stop();
        self.edited = Some(Instant::now() - DEBOUNCE);
        self.sent = None;
    }

    pub fn invalidate(&mut self) {
        self.now();
    }

    pub fn refresh(&mut self, pane: &mut Pane) {
        if pane.is_results() {
            self.invalidate();
        } else {
            pane.refresh();
        }
    }

    pub fn listing_generation(&self) -> u64 {
        self.listing_generation
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.stop();
        self.sent = None;
        self.status = None;
        self.content_terms.clear();
        self.label = None;
    }

    pub(super) fn stop(&mut self) {
        self.request = None;
        self.busy = false;
    }

    pub(super) fn start(
        &mut self,
        name: &'static str,
        wake: &Wake,
        work: impl FnOnce(&AtomicBool, &dyn Fn(Found)) + Send + 'static,
    ) {
        self.start_fallible(name, wake, move |cancel, report| {
            work(cancel, report);
            Ok(())
        });
    }

    pub(super) fn start_fallible(
        &mut self,
        name: &'static str,
        wake: &Wake,
        work: impl FnOnce(&AtomicBool, &dyn Fn(Found)) -> Result<(), String> + Send + 'static,
    ) {
        self.stop();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let worker_wake = wake.clone();
        let (tx, rx) = mpsc::sync_channel(QUEUED_SNAPSHOTS);
        match tasks::spawn(name, wake, cancel, move || {
            let report = |found| {
                if !worker_cancel.is_cancelled() && tx.send(found).is_ok() {
                    worker_wake.request();
                }
            };
            work(worker_cancel.flag(), &report)
        }) {
            Ok(task) => {
                self.listing_generation = task.generation();
                self.request = Some(Request {
                    task,
                    rx,
                    name,
                    final_seen: false,
                });
                self.busy = true;
            }
            Err(error) => self.fail(error.to_string()),
        }
    }

    pub(super) fn poll(&mut self) -> Option<Found> {
        let request = self.request.as_mut()?;
        let outcome = request.task.try_take();
        let mut latest = None;
        for _ in 0..QUEUED_SNAPSHOTS {
            let Ok(found) = request.rx.try_recv() else {
                break;
            };
            request.final_seen |= !found.partial;
            latest = Some(found);
        }
        if let Some(found) = &latest {
            self.status = Some(Status {
                count: found.entries.len(),
                total: found.total,
                elapsed: found.elapsed,
                indexed: found.indexed,
                error: None,
            });
        }
        if let Some(outcome) = outcome {
            let error = match outcome {
                Err(error) => Some(error.to_string()),
                Ok(Err(error)) => Some(error),
                Ok(Ok(())) if !request.final_seen => Some(
                    TaskError::Incomplete {
                        name: request.name.into(),
                    }
                    .to_string(),
                ),
                Ok(Ok(())) => None,
            };
            self.request = None;
            self.busy = false;
            if let Some(error) = error {
                self.fail(error);
            }
        }
        latest
    }

    fn fail(&mut self, error: String) {
        self.busy = false;
        let status = self.status.get_or_insert(Status {
            count: 0,
            total: 0,
            elapsed: Duration::ZERO,
            indexed: false,
            error: None,
        });
        status.error = Some(error);
    }
}

/// The tagged `paths` that still exist, are visible and match `query`.
pub(super) fn tagged(
    paths: &[PathBuf],
    query: Option<&Query>,
    vis: Visibility,
    cancel: &AtomicBool,
    start: Instant,
) -> Found {
    let mut found = Vec::new();
    for p in paths {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(e) = Entry::from_path(p) else {
            continue;
        };
        let shown = if e.hidden && e.system {
            vis.protected
        } else {
            vis.hidden || !e.hidden
        };
        if shown && query.is_none_or(|q| q.matches(&mut EntryItem::new(&e))) {
            found.push(e);
        }
    }
    let total = found.len();
    found.truncate(MAX_RESULTS);
    Found {
        entries: found,
        total,
        elapsed: start.elapsed(),
        indexed: false,
        partial: false,
    }
}

/// Walks `root` breadth-first, reporting matches every [`PARTIAL_EVERY`] and when done.
pub(super) fn walk(
    root: &Path,
    query: &Query,
    vis: Visibility,
    cancel: &AtomicBool,
    start: Instant,
    mut report: impl FnMut(Found),
) {
    let mut found: Vec<Entry> = Vec::new();
    let mut total = 0;
    let mut last = Instant::now();
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for de in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok(e) = Entry::from_dir_entry(&de) else {
                continue;
            };
            let shown = if e.hidden && e.system {
                vis.protected
            } else {
                vis.hidden || !e.hidden
            };
            if !shown {
                continue;
            }
            if e.is_dir && !e.is_link {
                queue.push_back(e.path.clone());
            }
            if query.matches(&mut EntryItem::new(&e)) {
                total += 1;
                if found.len() < MAX_RESULTS {
                    found.push(e);
                }
            }
        }
        if last.elapsed() >= PARTIAL_EVERY {
            last = Instant::now();
            report(Found {
                entries: found.clone(),
                total,
                elapsed: start.elapsed(),
                indexed: false,
                partial: true,
            });
        }
    }
    report(Found {
        entries: found,
        total,
        elapsed: start.elapsed(),
        indexed: false,
        partial: false,
    });
}

/// A `content:` search of the search box: our content index and Everything (when running)
/// together, or a walk that reads the files when neither covers the folder.
pub(super) struct ContentJob {
    pub(super) folder: PathBuf,
    pub(super) terms: Vec<String>,
    /// The rest of the query (names, sizes, dates…), applied to every hit.
    pub(super) query: Option<Query>,
    pub(super) vis: Visibility,
    pub(super) everything: bool,
    pub(super) index: Option<Arc<crate::content_svc::Shared>>,
}

impl ContentJob {
    pub(super) fn keep(&self, e: &Entry) -> bool {
        let shown = if e.hidden && e.system {
            self.vis.protected
        } else {
            self.vis.hidden || !e.hidden
        };
        shown
            && !e.is_dir
            && self
                .query
                .as_ref()
                .is_none_or(|q| q.matches(&mut EntryItem::new(e)))
    }

    pub(super) fn run(
        &self,
        cancel: &AtomicBool,
        mut report: impl FnMut(Found),
    ) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let start = Instant::now();
        let mut errors = documents::ReadErrors::default();
        let mut seen = std::collections::HashSet::new();
        let mut found: Vec<Entry> = Vec::new();
        let mut total = 0;
        let mut add = |e: Entry, found: &mut Vec<Entry>, total: &mut usize| {
            if seen.insert(e.path.to_string_lossy().to_lowercase()) {
                *total += 1;
                if found.len() < MAX_RESULTS {
                    found.push(e);
                }
            }
        };
        let everything = self.everything
            && crate::everything::info().is_some_and(|i| i.db_loaded)
            && self.folder.is_absolute();
        // Our index first: it's the quick one, and it reads Office and PDF files.
        let mut covered = false;
        if let Some(ix) = &self.index
            && ix.covers(&self.folder)?
        {
            if let Some(searcher) = ix.searcher()? {
                let terms = crate::content_svc::index_terms(&self.terms);
                let scope = crate::index_svc::index_path(&self.folder);
                for p in searcher.search(&terms, Some(&scope), MAX_RESULTS, cancel)? {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if let Ok(e) = Entry::from_path(Path::new(&p))
                        && self.keep(&e)
                    {
                        add(e, &mut found, &mut total);
                    }
                }
                covered = ix.ready();
            }
            if covered || everything {
                report(Found {
                    entries: found.clone(),
                    total,
                    elapsed: start.elapsed(),
                    indexed: true,
                    partial: everything,
                });
            }
        }
        if everything {
            let mut q = crate::everything::scope(&self.folder);
            for t in &self.terms {
                if t.contains(char::is_whitespace) {
                    q.push_str(&format!(" content:\"{t}\""));
                } else {
                    q.push_str(&format!(" content:{t}"));
                }
            }
            if let Ok(r) = crate::everything::query(&q, 0, MAX_RESULTS as u32) {
                for h in r.hits {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let e = h.entry();
                    if self.keep(&e) {
                        add(e, &mut found, &mut total);
                    }
                }
                covered = true;
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
        }
        if covered {
            report(Found {
                entries: found,
                total,
                elapsed: start.elapsed(),
                indexed: true,
                partial: false,
            });
            return Ok(());
        }
        // Neither index covers the folder: read the files.
        let mut last = Instant::now();
        let mut queue = std::collections::VecDeque::from([self.folder.clone()]);
        while let Some(dir) = queue.pop_front() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let rd = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) => {
                    errors.record(&dir, error);
                    continue;
                }
            };
            for de in rd {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let de = match de {
                    Ok(entry) => entry,
                    Err(error) => {
                        errors.record(&dir, error);
                        continue;
                    }
                };
                let e = match Entry::from_dir_entry(&de) {
                    Ok(entry) => entry,
                    Err(error) => {
                        errors.record(&de.path(), error);
                        continue;
                    }
                };
                if e.is_dir {
                    let shown = if e.hidden && e.system {
                        self.vis.protected
                    } else {
                        self.vis.hidden || !e.hidden
                    };
                    if shown && !e.is_link {
                        queue.push_back(e.path.clone());
                    }
                    continue;
                }
                if !lucis_rover_content::extract::wanted(
                    &e.name.to_string_lossy(),
                    e.size.unwrap_or(0),
                ) || !self.keep(&e)
                {
                    continue;
                }
                let document = match documents::read(&e.path, TextPolicy::Document, cancel) {
                    Ok(document) => document,
                    Err(_) if cancel.load(Ordering::Relaxed) => return Ok(()),
                    Err(error) => {
                        errors.record(&e.path, error);
                        continue;
                    }
                };
                if document
                    .contents
                    .into_text()
                    .is_some_and(|text| crate::content_svc::text_matches(&text, &self.terms))
                {
                    add(e, &mut found, &mut total);
                }
                if last.elapsed() >= PARTIAL_EVERY {
                    last = Instant::now();
                    report(Found {
                        entries: found.clone(),
                        total,
                        elapsed: start.elapsed(),
                        indexed: false,
                        partial: true,
                    });
                }
            }
        }
        report(Found {
            entries: found,
            total,
            elapsed: start.elapsed(),
            indexed: false,
            partial: false,
        });
        errors.into_result()
    }
}

/// Lets the query language evaluate a listed [`Entry`].
pub(super) struct EntryItem<'a> {
    pub(super) e: &'a Entry,
    pub(super) name: String,
    pub(super) path: Option<String>,
}

impl<'a> EntryItem<'a> {
    pub(super) fn new(e: &'a Entry) -> Self {
        Self {
            e,
            name: e.name.to_string_lossy().into_owned(),
            path: None,
        }
    }
}

impl Item for EntryItem<'_> {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_dir(&self) -> bool {
        self.e.is_dir
    }
    fn path(&mut self) -> &str {
        self.path
            .get_or_insert_with(|| self.e.path.to_string_lossy().into_owned())
    }
    fn size(&mut self) -> Option<u64> {
        self.e.size
    }
    fn modified(&mut self) -> Option<i64> {
        self.e
            .modified
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    }
    fn created(&mut self) -> Option<i64> {
        None
    }
}

pub(super) fn full_path(ix: &Index, id: u32) -> PathBuf {
    let mut p = ix.path(id);
    if !p.contains('\\') {
        p.push('\\');
    }
    PathBuf::from(p)
}

/// A file-list entry built from an index record.
pub(crate) fn entry_of(ix: &Index, id: u32) -> Entry {
    let rec = ix.rec(id);
    let name = ix.name(id).to_owned();
    let is_dir = rec.flags & F_DIR != 0;
    let extension = if is_dir {
        String::new()
    } else {
        Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    Entry {
        name: OsString::from(&name),
        sort_name: name.to_lowercase(),
        extension,
        path: full_path(ix, id),
        is_dir,
        is_link: rec.flags & F_REPARSE != 0,
        hidden: rec.flags & F_HIDDEN != 0,
        system: rec.flags & F_SYSTEM != 0,
        readonly: false,
        encrypted: false,
        compressed: false,
        size: (!is_dir && rec.size != UNKNOWN_SIZE).then_some(rec.size),
        modified: (rec.mtime > 0).then(|| UNIX_EPOCH + Duration::from_secs(rec.mtime as u64)),
        display_name: name,
    }
}

pub(crate) fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
