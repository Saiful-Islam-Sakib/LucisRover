//! Keeps the full-text content index of every fixed drive. It follows the instant name index:
//! whenever that index changes (it watches the drives live), the files whose size or date
//! changed are read again, new files are added and deleted ones dropped. Reading happens on a
//! low-priority background thread; the index lives in `%LOCALAPPDATA%\LucisRover\content`.
//!
//! Also holds the `content:` query helpers and the background snippet reader shared by the
//! search box and the Search drawer.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use lucis_rover_content::{
    extract,
    store::{Searcher, Stamp, Store},
};
use lucis_rover_index::store::{F_DELETED, F_DIR, F_REPARSE, F_SYSTEM, UNKNOWN_SIZE};

use crate::index_svc;

/// Folder names never indexed (anywhere below a drive).
pub(crate) const DEFAULT_EXCLUDES: &[&str] = &[
    r"?:\Windows",
    r"?:\Program Files",
    r"?:\Program Files (x86)",
    r"?:\ProgramData",
    r"?:\$Recycle.Bin",
    r"?:\System Volume Information",
    r"?:\Recovery",
    "AppData",
    "node_modules",
    ".git",
    "target",
    ".cargo",
    ".rustup",
    ".vs",
    "__pycache__",
    ".venv",
    ".nuget",
    ".gradle",
    ".m2",
    ".npm",
    ".cache",
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Phase {
    Starting,
    /// Waiting for the name index to be loaded.
    Waiting,
    Indexing,
    Ready,
    Failed(String),
}

pub(crate) struct Shared {
    searcher: Mutex<Option<Searcher>>,
    phase: Mutex<Phase>,
    /// Files with text in the index.
    pub docs: AtomicU64,
    /// Files read so far in this pass, and the pass's total.
    pub done: AtomicUsize,
    pub queued: AtomicUsize,
    current: Mutex<String>,
    stop: AtomicBool,
    rebuild: AtomicBool,
    /// Bumped after each commit (search results may have changed).
    pub changes: AtomicU64,
    excludes: Mutex<Excludes>,
    names: Arc<index_svc::Shared>,
    repaint: egui::Context,
}

impl Shared {
    pub fn searcher(&self) -> Option<Searcher> {
        self.searcher.lock().unwrap().clone()
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap().clone()
    }

    pub fn current(&self) -> String {
        self.current.lock().unwrap().clone()
    }

    /// Whether search results can come from the index alone.
    pub fn ready(&self) -> bool {
        self.phase() == Phase::Ready
    }

    /// Whether `folder` is below an indexed drive and not excluded.
    pub fn covers(&self, folder: &Path) -> bool {
        let p = index_svc::index_path(folder);
        let ex = self.excludes.lock().unwrap();
        !p.starts_with(r"\\")
            && !p
                .split('\\')
                .skip(1)
                .any(|seg| ex.names.contains(&seg.to_lowercase()))
            && !ex.excluded_path(&p.to_lowercase())
    }

    fn set_phase(&self, p: Phase) {
        *self.phase.lock().unwrap() = p;
        self.repaint.request_repaint();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Excluded folders: bare names match anywhere; paths (`?:` = any drive) match their subtree.
#[derive(Default, Clone, PartialEq)]
struct Excludes {
    names: HashSet<String>,
    paths: Vec<String>,
}

impl Excludes {
    fn new(list: &[String]) -> Self {
        let mut e = Excludes::default();
        for s in list {
            let s = s.trim().trim_end_matches('\\').to_lowercase();
            if s.is_empty() {
                continue;
            }
            if s.contains('\\') || s.contains(':') {
                e.paths.push(s);
            } else {
                e.names.insert(s);
            }
        }
        e
    }

    fn excluded_path(&self, lower: &str) -> bool {
        self.paths.iter().any(|p| {
            let p = p.as_str();
            let (pat, rest) = match p.strip_prefix("?:") {
                Some(r) => (r, lower.get(2..).unwrap_or("")),
                None => (p, lower),
            };
            rest.starts_with(pat) && matches!(rest.as_bytes().get(pat.len()), None | Some(b'\\'))
        })
    }
}

#[derive(Default)]
pub(crate) struct ContentService {
    shared: Option<Arc<Shared>>,
}

impl ContentService {
    /// Starts or stops content indexing to match the settings.
    pub fn configure(
        &mut self,
        enabled: bool,
        names: Option<&Arc<index_svc::Shared>>,
        excludes: &[String],
        ctx: &egui::Context,
    ) {
        let want = enabled.then_some(names).flatten();
        match (&self.shared, want) {
            (Some(s), Some(n)) if Arc::ptr_eq(&s.names, n) => {
                let ex = Excludes::new(excludes);
                let mut cur = s.excludes.lock().unwrap();
                if *cur != ex {
                    *cur = ex;
                    // Re-diff against the new exclusions.
                    s.changes.fetch_add(1, Ordering::Relaxed);
                }
            }
            (None, None) => {}
            (Some(s), _) => {
                s.stop.store(true, Ordering::Relaxed);
                self.shared = None;
                self.configure(enabled, names, excludes, ctx);
            }
            (None, Some(n)) => {
                let shared = Arc::new(Shared {
                    searcher: Mutex::new(None),
                    phase: Mutex::new(Phase::Starting),
                    docs: AtomicU64::new(0),
                    done: AtomicUsize::new(0),
                    queued: AtomicUsize::new(0),
                    current: Mutex::new(String::new()),
                    stop: AtomicBool::new(false),
                    rebuild: AtomicBool::new(false),
                    changes: AtomicU64::new(0),
                    excludes: Mutex::new(Excludes::new(excludes)),
                    names: n.clone(),
                    repaint: ctx.clone(),
                });
                let s = shared.clone();
                thread::Builder::new()
                    .name("content-index".into())
                    .spawn(move || run(s))
                    .ok();
                self.shared = Some(shared);
            }
        }
    }

    pub fn shared(&self) -> Option<&Arc<Shared>> {
        self.shared.as_ref()
    }

    /// Forgets the index and reads every file again.
    pub fn rebuild(&self) {
        if let Some(s) = &self.shared {
            s.rebuild.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for ContentService {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Ordering::Relaxed);
        }
    }
}

fn index_dir() -> Option<PathBuf> {
    let dir = if std::env::var_os("LUCIS_ROVER_CONFIG_DIR").is_some() {
        crate::session::Session::dir()?
    } else {
        dirs::data_local_dir()?.join("LucisRover")
    };
    Some(dir.join("content"))
}

const COMMIT_EVERY: Duration = Duration::from_secs(15);
const COMMIT_FILES: usize = 400;
/// Don't re-diff more often than this while the name index keeps changing.
const DIFF_GAP: Duration = Duration::from_secs(10);

fn run(shared: Arc<Shared>) {
    lucis_rover_index::walk::background_priority();
    let Some(dir) = index_dir() else {
        shared.set_phase(Phase::Failed("No folder for the content index.".into()));
        return;
    };
    let mut store = match Store::open(&dir) {
        Ok(s) => s,
        Err(e) => {
            shared.set_phase(Phase::Failed(format!(
                "Couldn't open the content index: {e}"
            )));
            return;
        }
    };
    *shared.searcher.lock().unwrap() = Some(store.reader());
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    shared.set_phase(Phase::Waiting);

    let mut seen: Option<(u64, u64, u64)> = None;
    let mut last_diff: Option<Instant> = None;
    while !shared.stopped() {
        if shared.rebuild.swap(false, Ordering::Relaxed) {
            if let Err(e) = store.clear() {
                shared.set_phase(Phase::Failed(format!(
                    "Couldn't clear the content index: {e}"
                )));
            }
            shared.docs.store(0, Ordering::Relaxed);
            seen = None;
        }
        let names = &shared.names;
        let ready = !matches!(names.phase(), index_svc::Phase::Loading);
        let now = (
            names.epoch.load(Ordering::Relaxed),
            names.changes.load(Ordering::Relaxed),
            shared.changes.load(Ordering::Relaxed),
        );
        let due = last_diff.is_none_or(|t| t.elapsed() >= DIFF_GAP);
        if !ready || names.read().is_empty() {
            thread::sleep(Duration::from_millis(500));
            continue;
        }
        if seen == Some(now) || !due {
            thread::sleep(Duration::from_millis(500));
            continue;
        }
        seen = Some(now);
        last_diff = Some(Instant::now());
        let excludes = shared.excludes.lock().unwrap().clone();
        let (work, gone) = diff(&shared, &store, &excludes);
        if shared.stopped() {
            break;
        }
        for k in gone {
            let _ = store.remove(&k);
        }
        if work.is_empty() {
            finish(&shared, &mut store);
            continue;
        }
        shared.set_phase(Phase::Indexing);
        shared.done.store(0, Ordering::Relaxed);
        shared.queued.store(work.len(), Ordering::Relaxed);
        let mut last_commit = Instant::now();
        for (path, stamp) in work {
            if shared.stopped() || shared.rebuild.load(Ordering::Relaxed) {
                break;
            }
            *shared.current.lock().unwrap() = path.clone();
            let p = Path::new(&path);
            // Stamps from a fast (NTFS table) index lack sizes and dates: read them now.
            let stamp = if stamp.mtime == 0 || stamp.size == UNKNOWN_SIZE {
                std::fs::metadata(p).map(|m| stamp_of(&m)).unwrap_or(stamp)
            } else {
                stamp
            };
            let text = extract::extract(p).ok().flatten();
            let _ = store.put(&path, stamp, text.as_deref());
            shared.done.fetch_add(1, Ordering::Relaxed);
            if store.pending() >= COMMIT_FILES || last_commit.elapsed() >= COMMIT_EVERY {
                commit(&shared, &mut store);
                last_commit = Instant::now();
            }
        }
        finish(&shared, &mut store);
    }
    commit(&shared, &mut store);
}

fn finish(shared: &Shared, store: &mut Store) {
    commit(shared, store);
    shared.current.lock().unwrap().clear();
    if !shared.stopped() {
        shared.set_phase(Phase::Ready);
    }
}

fn commit(shared: &Shared, store: &mut Store) {
    if store.pending() == 0 {
        return;
    }
    if let Err(e) = store.commit() {
        shared.set_phase(Phase::Failed(format!(
            "Couldn't save the content index: {e}"
        )));
        return;
    }
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    shared.changes.fetch_add(1, Ordering::Relaxed);
    shared.repaint.request_repaint();
}

fn stamp_of(m: &std::fs::Metadata) -> Stamp {
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs().min(u32::MAX as u64) as u32);
    Stamp {
        mtime,
        size: m.len(),
    }
}

/// Files to (re)read, newest first, and index keys to drop.
fn diff(shared: &Shared, store: &Store, ex: &Excludes) -> (Vec<(String, Stamp)>, Vec<String>) {
    let ix = shared.names.read();
    let mut live: HashSet<String> = HashSet::new();
    let mut work: Vec<(String, Stamp)> = Vec::new();
    let mut stack: Vec<(u32, String)> = ix
        .roots()
        .iter()
        .map(|&r| (r, ix.name(r).to_owned()))
        .collect();
    while let Some((dir, path)) = stack.pop() {
        if shared.stopped() {
            return (Vec::new(), Vec::new());
        }
        for c in ix.children(dir) {
            let r = ix.rec(c);
            if r.flags & F_DELETED != 0 {
                continue;
            }
            let name = ix.name(c);
            let mut full = String::with_capacity(path.len() + name.len() + 1);
            full.push_str(&path);
            full.push('\\');
            full.push_str(name);
            if r.flags & F_DIR != 0 {
                let lower = name.to_lowercase();
                if r.flags & F_REPARSE != 0
                    || (r.flags & F_SYSTEM != 0 && name.starts_with('$'))
                    || ex.names.contains(&lower)
                    || ex.excluded_path(&full.to_lowercase())
                {
                    continue;
                }
                stack.push((c, full));
                continue;
            }
            let size = if r.size == UNKNOWN_SIZE { 0 } else { r.size };
            if !extract::wanted(name, size) {
                continue;
            }
            let key = full.to_lowercase();
            let stamp = Stamp {
                mtime: r.mtime,
                size: r.size,
            };
            let changed = match store.state.get(&key) {
                None => true,
                // Without real stamps (fast index) only new files count as changed.
                Some(_) if r.mtime == 0 || r.size == UNKNOWN_SIZE => false,
                Some(old) => *old != stamp,
            };
            if changed {
                work.push((full, stamp));
            }
            live.insert(key);
        }
    }
    drop(ix);
    let gone = store
        .state
        .keys()
        .filter(|k| !live.contains(*k))
        .cloned()
        .collect();
    work.sort_by_key(|a| std::cmp::Reverse(a.1.mtime));
    (work, gone)
}

/// Splits `content:` terms out of a search-box query: `content:word`, `content:"a phrase"`.
/// Returns the terms and the rest of the query.
pub(crate) fn split_query(text: &str) -> (Vec<String>, String) {
    let mut terms = Vec::new();
    let mut rest = String::new();
    let mut chars = text.char_indices().peekable();
    let lower = text.to_lowercase();
    while let Some((i, c)) = chars.next() {
        let at_word = i == 0 || text[..i].ends_with(char::is_whitespace);
        if at_word && lower[i..].starts_with("content:") {
            let start = i + "content:".len();
            let body = &text[start..];
            let (term, used) = if let Some(q) = body.strip_prefix('"') {
                let end = q.find('"').unwrap_or(q.len());
                (q[..end].to_owned(), 1 + end + usize::from(end < q.len()))
            } else {
                let end = body.find(char::is_whitespace).unwrap_or(body.len());
                (body[..end].to_owned(), end)
            };
            if !term.trim().is_empty() {
                terms.push(term.trim().to_owned());
            }
            let skip_to = start + used;
            while chars.peek().is_some_and(|&(j, _)| j < skip_to) {
                chars.next();
            }
            continue;
        }
        rest.push(c);
    }
    (terms, rest.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The words and quoted phrases of a free-text contents field.
pub(crate) fn field_terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut parts = text.split('"');
    let mut quoted = false;
    for part in parts.by_ref() {
        if quoted {
            if !part.trim().is_empty() {
                out.push(part.trim().to_owned());
            }
        } else {
            out.extend(part.split_whitespace().map(str::to_owned));
        }
        quoted = !quoted;
    }
    out
}

/// Terms for the index: unquoted single words also match as prefixes (`budg` → `budget`),
/// closer to the substring matching of a folder walk.
pub(crate) fn index_terms(terms: &[String]) -> Vec<String> {
    terms
        .iter()
        .map(|t| {
            if t.contains(char::is_whitespace) || t.contains(['*', '?']) {
                t.clone()
            } else {
                format!("{t}*")
            }
        })
        .collect()
}

/// Whether `text` contains every term (case-insensitive; phrases as written, `*`/`?` ignored).
pub(crate) fn text_matches(text: &str, terms: &[String]) -> bool {
    let lower = text.to_lowercase();
    terms.iter().all(|t| {
        let t = t.to_lowercase();
        t.split(['*', '?'])
            .filter(|p| !p.is_empty())
            .all(|p| lower.contains(p))
    })
}

/// Reads matching lines for content-search results in the background, one file at a time.
pub(crate) struct Snippets {
    terms: Vec<String>,
    map: HashMap<PathBuf, Option<String>>,
    pending: HashSet<PathBuf>,
    /// Shared with the worker: requested paths (newest last), the terms, and a generation that
    /// changes with the terms so stale answers are dropped.
    queue: Arc<Mutex<Vec<PathBuf>>>,
    worker_terms: Arc<Mutex<Vec<String>>>,
    generation: Arc<AtomicU64>,
    tx: mpsc::Sender<(u64, PathBuf, Option<String>)>,
    rx: mpsc::Receiver<(u64, PathBuf, Option<String>)>,
    worker: bool,
}

impl Default for Snippets {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Snippets {
            terms: Vec::new(),
            map: HashMap::new(),
            pending: HashSet::new(),
            queue: Arc::default(),
            worker_terms: Arc::default(),
            generation: Arc::default(),
            tx,
            rx,
            worker: false,
        }
    }
}

pub(crate) const SNIPPET_WIDTH: usize = 140;

impl Snippets {
    /// The matching line of `path` for `terms`: `None` while it's being read, `Some(None)`
    /// when the file has no matching line.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        terms: &[String],
    ) -> Option<Option<String>> {
        if terms.is_empty() {
            return None;
        }
        while let Ok((g, p, s)) = self.rx.try_recv() {
            if g == self.generation.load(Ordering::Relaxed) {
                self.pending.remove(&p);
                self.map.insert(p, s);
            }
        }
        if self.terms != terms {
            self.terms = terms.to_vec();
            self.map.clear();
            self.pending.clear();
            self.queue.lock().unwrap().clear();
            *self.worker_terms.lock().unwrap() = self.terms.clone();
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(s) = self.map.get(path) {
            return Some(s.clone());
        }
        if !self.pending.insert(path.to_owned()) {
            return None;
        }
        self.queue.lock().unwrap().push(path.to_owned());
        if !self.worker {
            self.worker = true;
            let (queue, terms, generation, tx, ctx) = (
                self.queue.clone(),
                self.worker_terms.clone(),
                self.generation.clone(),
                self.tx.clone(),
                ctx.clone(),
            );
            thread::Builder::new()
                .name("snippets".into())
                .spawn(move || {
                    loop {
                        // Newest requests first: they're the rows on screen now.
                        let next = queue.lock().unwrap().pop();
                        let Some(p) = next else {
                            thread::sleep(Duration::from_millis(60));
                            continue;
                        };
                        let g = generation.load(Ordering::Relaxed);
                        let terms = terms.lock().unwrap().clone();
                        let s =
                            read_text(&p).and_then(|t| extract::snippet(&t, &terms, SNIPPET_WIDTH));
                        if tx.send((g, p, s)).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                })
                .ok();
        }
        None
    }
}

/// The text of a file for matching: parsed documents, or any other file that decodes as text.
pub(crate) fn read_text(p: &Path) -> Option<String> {
    let name = p.file_name()?.to_string_lossy();
    if extract::kind_of(&extract::ext_of(&name)).is_some() {
        return extract::extract(p).ok().flatten();
    }
    let len = std::fs::metadata(p).ok()?.len();
    if len > extract::MAX_TEXT_BYTES {
        return None;
    }
    extract::decode_text(&std::fs::read(p).ok()?)
}
#[cfg(test)]
mod tests {
    use super::*;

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
}
