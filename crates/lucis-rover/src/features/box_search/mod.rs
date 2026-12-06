//! The toolbar search box: as you type, finds matches in the current folder and every folder
//! below it and shows them in the file list. Uses the file-name index (Everything-style, results
//! in milliseconds and kept live) when the folder is indexed; otherwise walks the folder with the
//! same query language, showing results as they're found.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

use lucis_rover_core::entry::Entry;
use lucis_rover_index::{
    query::{Item, Query},
    store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, Index, SortBy, UNKNOWN_SIZE, Visibility},
};

use crate::app::{App, Msg};

/// More results than this are cut off (the list stays fast; refine the query to narrow down).
pub(crate) const MAX_RESULTS: usize = 20_000;
/// Wait this long after the last keystroke before searching.
const DEBOUNCE: Duration = Duration::from_millis(120);
/// A walking search reports what it has found this often.
const PARTIAL_EVERY: Duration = Duration::from_millis(300);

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
struct Key {
    text: String,
    folder: PathBuf,
    hidden: bool,
    protected: bool,
    /// Index epoch and change counter: results are refreshed when the index changes.
    epoch: u64,
    changes: u64,
    /// Tag edits refresh `tag:` searches.
    tags: u64,
    /// Content index commits refresh `content:` searches.
    content: u64,
}

/// One tab's search box.
#[derive(Default)]
pub(crate) struct BoxSearch {
    pub text: String,
    edited: Option<Instant>,
    sent: Option<Key>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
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

impl BoxSearch {
    pub fn edited(&mut self) {
        self.edited = Some(Instant::now());
        self.label = None;
    }

    /// Searches right away (Enter) instead of waiting for the typing pause.
    pub fn now(&mut self) {
        self.edited = Some(Instant::now() - DEBOUNCE);
        self.sent = None;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.stop();
        self.sent = None;
        self.status = None;
        self.content_terms.clear();
        self.label = None;
    }

    fn stop(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.busy = false;
    }
}

impl App {
    /// Starts, refreshes or ends the search of each visible tab. Call once per frame.
    pub(crate) fn drive_box_search(&mut self) {
        let (epoch, changes) = self.index.shared().map_or((0, 0), |s| {
            (
                s.epoch.load(Ordering::Relaxed),
                s.changes.load(Ordering::Relaxed),
            )
        });
        let content_changes = self
            .content
            .shared()
            .map_or(0, |c| c.changes.load(Ordering::Relaxed));
        let (hidden, protected) = (self.settings.show_hidden, self.settings.show_protected);
        for s in 0..2 {
            let tab = self.sides[s].tabs.active_mut();
            let id = tab.id;
            let folder = tab.pane.current().map(Path::to_path_buf);
            let b = &mut tab.search;
            // Opening a folder from the results leaves the search.
            if b.sent
                .as_ref()
                .is_some_and(|k| Some(&k.folder) != folder.as_ref())
            {
                b.clear();
                continue;
            }
            let text = b.text.trim();
            let Some(folder) = folder.filter(|f| !text.is_empty() && f.is_absolute()) else {
                if b.sent.is_some() || tab.pane.is_results() {
                    b.clear();
                    tab.pane.end_results();
                }
                continue;
            };
            let key = Key {
                text: text.to_owned(),
                folder,
                hidden,
                protected,
                epoch,
                changes,
                tags: self.tags.rev,
                content: content_changes,
            };
            if b.sent.as_ref() == Some(&key) {
                continue;
            }
            let typed = b
                .sent
                .as_ref()
                .is_none_or(|k| k.text != key.text || k.folder != key.folder);
            if typed && b.edited.is_some_and(|t| t.elapsed() < DEBOUNCE) {
                self.ctx.request_repaint_after(DEBOUNCE);
                continue;
            }
            // Index changes only matter to results that came from the index.
            if !typed
                && b.sent.as_ref().is_some_and(|k| {
                    k.hidden == key.hidden
                        && k.protected == key.protected
                        && k.tags == key.tags
                        && k.content == key.content
                })
                && b.status.as_ref().is_some_and(|st| !st.indexed)
            {
                b.sent = Some(key);
                continue;
            }
            b.stop();
            b.sent = Some(key.clone());
            b.generation += 1;
            b.busy = true;
            let cancel = Arc::new(AtomicBool::new(false));
            b.cancel = Some(cancel.clone());
            let (tag_terms, rest) = crate::tags::split_query(&key.text);
            if !tag_terms.is_empty() {
                let rest = rest.trim();
                let query = if rest.is_empty() {
                    None
                } else {
                    match Query::parse(rest) {
                        Ok(q) => Some(q),
                        Err(e) => {
                            b.busy = false;
                            b.status = Some(Status {
                                count: 0,
                                total: 0,
                                elapsed: Duration::ZERO,
                                indexed: false,
                                error: Some(e),
                            });
                            continue;
                        }
                    }
                };
                let paths = self.tags.matching(&tag_terms);
                let generation = b.generation;
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                let vis = Visibility { hidden, protected };
                thread::Builder::new()
                    .name("tag-search".into())
                    .spawn(move || {
                        let start = Instant::now();
                        let found = tagged(&paths, query.as_ref(), vis, &cancel, start);
                        if !cancel.load(Ordering::Relaxed)
                            && tx
                                .send(Msg::BoxSearch(id, generation, Box::new(Ok(found))))
                                .is_ok()
                        {
                            ctx.request_repaint();
                        }
                    })
                    .ok();
                continue;
            }
            let (content_terms, rest) = crate::content_svc::split_query(&key.text);
            b.content_terms = content_terms.clone();
            if !content_terms.is_empty() {
                let query = if rest.is_empty() {
                    None
                } else {
                    match Query::parse(&rest) {
                        Ok(q) => Some(q),
                        Err(e) => {
                            b.busy = false;
                            b.status = Some(Status {
                                count: 0,
                                total: 0,
                                elapsed: Duration::ZERO,
                                indexed: false,
                                error: Some(e),
                            });
                            continue;
                        }
                    }
                };
                let generation = b.generation;
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                let job = ContentJob {
                    folder: key.folder.clone(),
                    terms: content_terms,
                    query,
                    vis: Visibility { hidden, protected },
                    everything: self.settings.everything_ipc,
                    index: self.content.shared().cloned(),
                };
                thread::Builder::new()
                    .name("content-search".into())
                    .spawn(move || {
                        job.run(&cancel, |found| {
                            if !cancel.load(Ordering::Relaxed)
                                && tx
                                    .send(Msg::BoxSearch(id, generation, Box::new(Ok(found))))
                                    .is_ok()
                            {
                                ctx.request_repaint();
                            }
                        });
                    })
                    .ok();
                continue;
            }
            let query = match Query::parse(&key.text) {
                Ok(q) => q,
                Err(e) => {
                    b.busy = false;
                    b.status = Some(Status {
                        count: 0,
                        total: 0,
                        elapsed: Duration::ZERO,
                        indexed: false,
                        error: Some(e),
                    });
                    continue;
                }
            };
            let generation = b.generation;
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            let shared = self.index.shared().cloned();
            let vis = Visibility { hidden, protected };
            thread::Builder::new()
                .name("box-search".into())
                .spawn(move || {
                    let send = |r: Result<Found, String>| {
                        if !cancel.load(Ordering::Relaxed)
                            && tx.send(Msg::BoxSearch(id, generation, Box::new(r))).is_ok()
                        {
                            ctx.request_repaint();
                        }
                    };
                    let start = Instant::now();
                    if let Some(shared) = shared {
                        let ix = shared.read();
                        if let Some(scope) = ix.lookup(&crate::index_svc::index_path(&key.folder)) {
                            let Some(mut ids) = ix.search(&query, Some(scope), vis, &cancel) else {
                                return;
                            };
                            let total = ids.len();
                            if total > MAX_RESULTS {
                                ix.sort(&mut ids, SortBy::Name, true);
                                ids.truncate(MAX_RESULTS);
                            }
                            let entries = ids.iter().map(|&i| entry_of(&ix, i)).collect();
                            drop(ix);
                            return send(Ok(Found {
                                entries,
                                total,
                                elapsed: start.elapsed(),
                                indexed: true,
                                partial: false,
                            }));
                        }
                    }
                    walk(&key.folder, &query, vis, &cancel, start, |found| {
                        send(Ok(found))
                    });
                })
                .ok();
        }
    }

    pub(crate) fn box_search_done(
        &mut self,
        tab_id: u64,
        generation: u64,
        r: Result<Found, String>,
    ) {
        for side in &mut self.sides {
            let Some(tab) = side.tabs.iter_mut().find(|t| t.id == tab_id) else {
                continue;
            };
            let b = &mut tab.search;
            if b.generation != generation || b.sent.is_none() {
                return;
            }
            match r {
                Ok(found) => {
                    b.busy = found.partial;
                    b.status = Some(Status {
                        count: found.entries.len(),
                        total: found.total,
                        elapsed: found.elapsed,
                        indexed: found.indexed,
                        error: None,
                    });
                    tab.pane.show_results(found.entries, found.elapsed);
                }
                Err(e) => {
                    b.busy = false;
                    b.status = Some(Status {
                        count: 0,
                        total: 0,
                        elapsed: Duration::ZERO,
                        indexed: false,
                        error: Some(e),
                    });
                }
            }
            return;
        }
    }
}

/// The tagged `paths` that still exist, are visible and match `query`.
fn tagged(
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
fn walk(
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
struct ContentJob {
    folder: PathBuf,
    terms: Vec<String>,
    /// The rest of the query (names, sizes, dates…), applied to every hit.
    query: Option<Query>,
    vis: Visibility,
    everything: bool,
    index: Option<Arc<crate::content_svc::Shared>>,
}

impl ContentJob {
    fn keep(&self, e: &Entry) -> bool {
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

    fn run(&self, cancel: &AtomicBool, mut report: impl FnMut(Found)) {
        let start = Instant::now();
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
        if let Some(ix) = self.index.as_ref().filter(|ix| ix.covers(&self.folder)) {
            covered = ix.ready();
            if let Some(searcher) = ix.searcher() {
                let terms = crate::content_svc::index_terms(&self.terms);
                let scope = crate::index_svc::index_path(&self.folder);
                if let Ok(paths) = searcher.search(&terms, Some(&scope), MAX_RESULTS, cancel) {
                    for p in paths {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Ok(e) = Entry::from_path(Path::new(&p))
                            && self.keep(&e)
                        {
                            add(e, &mut found, &mut total);
                        }
                    }
                }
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
                    let e = h.entry();
                    if self.keep(&e) {
                        add(e, &mut found, &mut total);
                    }
                }
                covered = true;
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
        }
        if covered {
            return report(Found {
                entries: found,
                total,
                elapsed: start.elapsed(),
                indexed: true,
                partial: false,
            });
        }
        // Neither index covers the folder: read the files.
        let mut last = Instant::now();
        let mut queue = std::collections::VecDeque::from([self.folder.clone()]);
        while let Some(dir) = queue.pop_front() {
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
                if lucis_rover_content::extract::extract(&e.path)
                    .ok()
                    .flatten()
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
    }
}

/// Lets the query language evaluate a listed [`Entry`].
struct EntryItem<'a> {
    e: &'a Entry,
    name: String,
    path: Option<String>,
}

impl<'a> EntryItem<'a> {
    fn new(e: &'a Entry) -> Self {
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

fn full_path(ix: &Index, id: u32) -> PathBuf {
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
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn walk_finds_matches_below_the_folder() {
        let root = std::env::temp_dir().join(format!("mp-boxsearch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a").join("b")).unwrap();
        fs::write(root.join("top.txt"), "x").unwrap();
        fs::write(root.join("a").join("b").join("deep.txt"), "x").unwrap();
        fs::write(root.join("a").join("skip.md"), "x").unwrap();
        let q = Query::parse("*.txt").unwrap();
        let vis = Visibility {
            hidden: false,
            protected: false,
        };
        let mut last = None;
        walk(
            &root,
            &q,
            vis,
            &AtomicBool::new(false),
            Instant::now(),
            |f| last = Some(f),
        );
        let f = last.unwrap();
        let _ = fs::remove_dir_all(&root);
        assert!(!f.partial);
        let mut names: Vec<_> = f.entries.iter().map(|e| e.display_name.clone()).collect();
        names.sort();
        assert_eq!(names, ["deep.txt", "top.txt"]);
    }
}
