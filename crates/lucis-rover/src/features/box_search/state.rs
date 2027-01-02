//! Feature state and non-rendering logic.

use crate::services::{
    change_log::{ChangedPaths, Revision},
    content_candidates::{self, Warmup},
    content_svc,
    documents::{self, TextPolicy},
    index_svc,
};
use lucis_rover_core::{
    entry::Entry,
    pane::Pane,
    tasks::{self, CancelToken, Task, TaskError, Wake},
};
use lucis_rover_index::{
    query::{Item, Query},
    store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, Index, UNKNOWN_SIZE, Visibility},
};
use lucis_rover_ops::names::is_within;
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

/// The most results to keep for a result limit setting, where 0 means no limit.
pub(crate) fn cap(limit: usize) -> usize {
    if limit == 0 { usize::MAX } else { limit }
}

const QUEUED_SNAPSHOTS: usize = 2;
/// How long a background refresh runs before the view shows it, so quick ones show nothing.
const QUIET_DELAY: Duration = Duration::from_millis(300);
/// Most index items an in-place update lists under one changed folder before searching again.
const PATCH_SUBTREE: usize = 20_000;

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
    pub(super) content: Revision,
}

impl Key {
    fn same_inputs(&self, other: &Self) -> bool {
        self.text == other.text
            && self.folder == other.folder
            && self.hidden == other.hidden
            && self.protected == other.protected
            && self.tags == other.tags
    }
}

/// One tab's search box.
#[derive(Default)]
pub(crate) struct BoxSearch {
    pub text: String,
    pub(super) edited: Option<Instant>,
    pub(super) sent: Option<Key>,
    shown: Option<Key>,
    request: Option<Request>,
    checked: Option<(Key, bool)>,
    global_changes: bool,
    listing_generation: u64,
    pub busy: bool,
    /// The running search is a background refresh, not one the user started.
    pub(super) quiet: bool,
    started: Option<Instant>,
    pub status: Option<Status>,
    /// The `content:` terms of the shown results (for matching-line snippets).
    pub content_terms: Vec<String>,
    /// Name of the saved search (virtual folder) this tab shows.
    pub label: Option<String>,
    /// The folder of the Search in files results this tab shows. They stay while the box is
    /// empty and the tab is in that folder; typing in the box replaces them.
    pub files: Option<std::path::PathBuf>,
}

/// What the status bar says about the shown results.
#[derive(Clone, Debug)]
pub(crate) struct Status {
    pub count: usize,
    pub total: usize,
    pub elapsed: Duration,
    pub indexed: bool,
    pub error: Option<String>,
    pub note: Option<String>,
}

pub(crate) struct Found {
    pub entries: Vec<Entry>,
    pub total: usize,
    pub elapsed: Duration,
    pub indexed: bool,
    pub note: Option<String>,
    /// More results may follow (a walking search still running).
    pub partial: bool,
    /// File aliases or incomplete reads prevent excluding changes outside this root.
    pub global_changes: bool,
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

    /// The tab's folder watcher saw a change. Results from the file-name index are left alone:
    /// its change tracking already updates them, in place where it can and quietly otherwise.
    pub fn folder_changed(&mut self, pane: &mut Pane) {
        let indexed = self.files.is_none()
            && self
                .status
                .as_ref()
                .is_some_and(|status| status.indexed && status.error.is_none());
        if !(indexed && pane.is_results()) {
            self.refresh(pane);
        }
    }

    /// How long until the view shows that a search is running: at once for one the user
    /// started, after [`QUIET_DELAY`] for a background refresh. `None` while nothing runs.
    pub fn busy_after(&self) -> Option<Duration> {
        if !self.busy {
            return None;
        }
        let waited = self.started.map_or(QUIET_DELAY, |at| at.elapsed());
        Some(if self.quiet {
            QUIET_DELAY.saturating_sub(waited)
        } else {
            Duration::ZERO
        })
    }

    pub fn listing_generation(&self) -> u64 {
        self.listing_generation
    }

    pub(super) fn defer_version_change(&self, key: &Key) -> bool {
        self.busy && self.sent.as_ref().is_some_and(|sent| sent.same_inputs(key))
    }

    pub(super) fn should_refresh(
        &mut self,
        key: &Key,
        names: Option<&index_svc::Shared>,
        content: Option<&content_svc::Shared>,
    ) -> Result<bool, String> {
        self.should_refresh_using(key, |previous, current| {
            Self::relevant_changes(previous, current, names, content)
        })
    }

    fn should_refresh_using(
        &mut self,
        key: &Key,
        resolve: impl FnOnce(&Key, &Key) -> Result<Option<bool>, String>,
    ) -> Result<bool, String> {
        if self.sent.as_ref() == Some(key) {
            return Ok(false);
        }
        let Some(sent) = &self.sent else {
            return Ok(true);
        };
        if !sent.same_inputs(key) {
            return Ok(true);
        }
        if self.content_terms.is_empty() {
            if self.busy {
                return Ok(false);
            }
            if (sent.epoch, sent.changes) == (key.epoch, key.changes)
                || self.status.as_ref().is_some_and(|status| !status.indexed)
            {
                self.sent = Some(key.clone());
                return Ok(false);
            }
            // Only name changes inside the searched folder matter to these results.
            let previous = Key {
                content: key.content,
                ..sent.clone()
            };
            return match resolve(&previous, key) {
                Ok(Some(false)) => {
                    self.sent = Some(key.clone());
                    Ok(false)
                }
                Ok(Some(true)) => Ok(true),
                Ok(None) => Ok(false),
                Err(error) => Err(error),
            };
        }
        if !self.busy && self.global_changes {
            return Ok(true);
        }
        let (needed, error) = if let Some((checked, needed)) = &self.checked
            && checked.same_inputs(key)
            && (*needed || checked == key)
        {
            (*needed, None)
        } else {
            match resolve(sent, key) {
                Ok(Some(needed)) => (needed, None),
                Ok(None) => return Ok(false),
                Err(error) => (true, Some(error)),
            }
        };
        self.checked = Some((key.clone(), needed));
        if !needed {
            // Until the walk finishes, unseen file aliases may still require these versions.
            if !self.busy {
                self.sent = Some(key.clone());
            }
            return Ok(false);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok(!self.busy)
    }

    /// Search in files results stay while the box is empty and `pane` still shows them in their
    /// folder; otherwise they end. Typing in the box forgets them so its own search takes over.
    /// True when this frame needs nothing else from the box.
    pub fn hold_files(&mut self, pane: &mut Pane) -> bool {
        let Some(files) = &self.files else {
            return false;
        };
        if !self.text.trim().is_empty() {
            self.files = None;
            self.label = None;
            self.content_terms.clear();
            return false;
        }
        if !(pane.is_results() && pane.current() == Some(files.as_path())) {
            self.clear();
            pane.end_results();
        }
        true
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.stop();
        self.sent = None;
        self.shown = None;
        self.status = None;
        self.content_terms.clear();
        self.global_changes = false;
        self.label = None;
        self.files = None;
    }

    pub(super) fn stop(&mut self) {
        self.request = None;
        self.busy = false;
        self.checked = None;
    }

    fn relevant_changes(
        previous: &Key,
        current: &Key,
        names: Option<&index_svc::Shared>,
        content: Option<&content_svc::Shared>,
    ) -> Result<Option<bool>, String> {
        if (previous.epoch, previous.changes) != (current.epoch, current.changes) {
            let Some(names) = names else {
                return Ok(Some(true));
            };
            let Some(paths) =
                names.try_changes_since((previous.epoch, previous.changes), &current.folder)?
            else {
                return Ok(None);
            };
            if paths.affects(&current.folder) {
                return Ok(Some(true));
            }
        }
        if previous.content != current.content {
            let Some(content) = content else {
                return Ok(Some(true));
            };
            let Some(paths) = content.try_changes_since(previous.content, &current.folder)? else {
                return Ok(None);
            };
            if paths.affects(&current.folder) {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    /// Applies name-index changes to shown indexed name results in place, so a file changing in
    /// the folder updates its row instead of running the whole search again. `Some(false)` when
    /// an in-place update can't be trusted and the search must run again; `None` to retry later.
    pub(super) fn patch(
        &mut self,
        key: &Key,
        names: &index_svc::Shared,
        pane: &mut Pane,
        limit: usize,
    ) -> Result<Option<bool>, String> {
        let Some(sent) = &self.sent else {
            return Ok(Some(false));
        };
        let complete = self.status.as_ref().is_some_and(|status| {
            status.indexed && status.error.is_none() && status.count == status.total
        });
        if self.busy
            || !complete
            || self.global_changes
            || !self.content_terms.is_empty()
            || !pane.is_results()
            || !sent.same_inputs(key)
            || sent.content != key.content
            || !crate::tags::split_query(&key.text).0.is_empty()
        {
            return Ok(Some(false));
        }
        let Ok(query) = Query::parse(&key.text) else {
            return Ok(Some(false));
        };
        let Some(ChangedPaths::Paths(changed)) =
            names.try_changes_since((sent.epoch, sent.changes), &key.folder)?
        else {
            return Ok(Some(false));
        };
        let Some(ix) = names.try_read()? else {
            return Ok(None);
        };
        let Some(scope) = ix.lookup(&index_svc::index_path(&key.folder)) else {
            return Ok(Some(false));
        };
        let vis = Visibility {
            hidden: key.hidden,
            protected: key.protected,
        };
        let mut entries = pane.all_entries().to_vec();
        for path in &changed {
            if is_within(&key.folder, path) {
                return Ok(Some(false)); // The folder itself or one above it changed.
            }
            if !is_within(path, &key.folder) {
                continue;
            }
            // Whatever was at or under the path goes; what the index has there now comes back.
            // Windows reports a folder whose contents changed, so folders take this path often.
            entries.retain(|e| !is_within(&e.path, path));
            let Some(id) = ix
                .lookup(&index_svc::index_path(path))
                .filter(|&id| ix.is_live(id))
            else {
                continue;
            };
            let (mut stack, mut seen) = (vec![id], 0);
            while let Some(i) = stack.pop() {
                seen += 1;
                if seen > PATCH_SUBTREE {
                    return Ok(Some(false)); // Too large to list on this thread; search again.
                }
                if ix.matches(&query, Some(scope), vis, i) {
                    entries.push(entry_of(&ix, i));
                }
                if ix.is_dir(i) {
                    stack.extend(ix.children(i));
                }
            }
        }
        drop(ix);
        if entries.len() > cap(limit) {
            return Ok(Some(false)); // A new search cuts the list at the limit and says so.
        }
        if let Some(status) = &mut self.status {
            status.count = entries.len();
            status.total = entries.len();
            pane.show_results(entries, status.elapsed);
        }
        self.sent = Some(key.clone());
        self.shown = Some(key.clone());
        Ok(Some(true))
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
        self.started = Some(Instant::now());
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

    pub(super) fn start_content(&mut self, job: ContentJob, wake: &Wake) {
        let stream = self
            .shown
            .as_ref()
            .zip(self.sent.as_ref())
            .is_none_or(|(shown, sent)| shown.text != sent.text || shown.folder != sent.folder);
        self.start_fallible("content-search", wake, move |cancel, report| {
            job.run(cancel, |found| {
                if stream || !found.partial {
                    report(found);
                }
            })
        });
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
            self.shown = self.sent.clone();
            self.global_changes = found.global_changes;
            self.status = Some(Status {
                count: found.entries.len(),
                total: found.total,
                elapsed: found.elapsed,
                indexed: found.indexed,
                error: None,
                note: found.note.clone(),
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
            note: None,
        });
        status.error = Some(error);
    }
}

/// The tagged `paths` that still exist, are visible and match `query`.
pub(super) fn tagged(
    paths: &[PathBuf],
    query: Option<&Query>,
    vis: Visibility,
    limit: usize,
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
    found.truncate(cap(limit));
    Found {
        entries: found,
        total,
        elapsed: start.elapsed(),
        indexed: false,
        note: None,
        partial: false,
        global_changes: false,
    }
}

/// Walks `root` breadth-first, reporting matches every [`PARTIAL_EVERY`] and when done.
pub(super) fn walk(
    root: &Path,
    query: &Query,
    vis: Visibility,
    limit: usize,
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
                if found.len() < cap(limit) {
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
                note: None,
                partial: true,
                global_changes: false,
            });
        }
    }
    report(Found {
        entries: found,
        total,
        elapsed: start.elapsed(),
        indexed: false,
        note: None,
        partial: false,
        global_changes: false,
    });
}

/// A `content:` search of the search box: our content index and Everything (when running)
/// together for verified early candidates, followed by an authoritative folder walk.
pub(super) struct ContentJob {
    pub(super) folder: PathBuf,
    pub(super) terms: Vec<String>,
    /// The rest of the query (names, sizes, dates…), applied to every hit.
    pub(super) query: Option<Query>,
    pub(super) vis: Visibility,
    /// The result limit setting (0 = none).
    pub(super) limit: usize,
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
            && lucis_rover_content::extract::wanted(&e.name.to_string_lossy(), e.size.unwrap_or(0))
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
        let candidates = content_candidates::Request {
            root: &self.folder,
            terms: &self.terms,
            cancel,
        };
        let mut warmup = Warmup::default();
        let mut warm_seen = std::collections::HashSet::new();
        let mut found: Vec<Entry> = Vec::new();
        let warnings = candidates.run(self.index.as_deref(), self.everything, |entries, notes| {
            for entry in entries {
                if cancel.load(Ordering::Acquire) {
                    return false;
                }
                if !self.keep(&entry) || !warmup.admit(&entry) {
                    continue;
                }
                let Some(mut entry) = candidates.current(&entry.path, notes) else {
                    continue;
                };
                if !self.keep(&entry) || !warm_seen.insert(entry.path.clone()) {
                    continue;
                }
                let document = match documents::read(&entry.path, TextPolicy::Document, cancel) {
                    Ok(document) => document,
                    Err(_) if cancel.load(Ordering::Acquire) => return false,
                    Err(error) => {
                        notes.record(&entry.path, error);
                        continue;
                    }
                };
                entry.size = Some(document.metadata.len());
                if self.keep(&entry)
                    && document
                        .contents
                        .into_text()
                        .is_some_and(|text| crate::content_svc::text_matches(&text, &self.terms))
                {
                    found.push(entry);
                }
            }
            report(Found {
                total: found.len(),
                entries: found.clone(),
                elapsed: start.elapsed(),
                indexed: true,
                note: notes.message(),
                partial: true,
                global_changes: true,
            });
            true
        });
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        // Token/prefix caches cannot prove literal recall. Do not retain stale warmup rows.
        found.clear();
        drop(warm_seen);
        let note = warnings
            .message()
            .map(|note| format!("{note}\nSearched the requested folder directly."));
        let mut errors = documents::ReadErrors::default();
        let mut global_changes = false;
        let mut seen = std::collections::HashSet::new();
        let mut total = 0;
        let mut add = |entry: Entry, found: &mut Vec<Entry>, total: &mut usize| {
            if seen.insert(entry.path.clone()) {
                *total += 1;
                if found.len() < cap(self.limit) {
                    found.push(entry);
                }
            }
        };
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
                let mut e = match Entry::from_dir_entry(&de) {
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
                if !self.keep(&e) {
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
                global_changes |= e.is_link || !document.single_link;
                e.size = Some(document.metadata.len());
                if self.keep(&e)
                    && document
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
                        note: note.clone(),
                        partial: true,
                        global_changes: true,
                    });
                }
            }
        }
        let result = errors.into_result();
        report(Found {
            entries: found,
            total,
            elapsed: start.elapsed(),
            indexed: false,
            note,
            partial: false,
            global_changes: global_changes || result.is_err(),
        });
        result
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
