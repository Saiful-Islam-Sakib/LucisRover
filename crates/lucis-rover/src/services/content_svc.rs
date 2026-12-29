//! Owned full-text maintenance following the name index, with portable-aware cache placement.
//!
//! Also holds the `content:` query helpers shared by the search box and the Search drawer.

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use lucis_rover_content::{extract, store::Searcher};
use lucis_rover_index::store::F_DIR;

use super::change_log::{self, ChangedPaths, History, PendingPaths, Revision};
pub(crate) use super::snippets::SNIPPET_WIDTH;
use super::tasks::{self, CancelToken, Task, Wake};
use crate::index_svc;

mod worker;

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
    Partial(String),
    /// Another process (another window) writes the index; this one searches it read-only.
    Elsewhere,
    Failed(String),
}

type NameRevision = index_svc::Revision;

struct Status {
    searcher: Option<Searcher>,
    phase: Phase,
    current: String,
    completed: Option<NameRevision>,
}

pub(crate) struct Shared {
    status: Mutex<Status>,
    /// Files with text in the index.
    pub docs: AtomicU64,
    /// Files read so far in this pass, and the pass's total.
    pub done: AtomicUsize,
    pub queued: AtomicUsize,
    cancel: CancelToken,
    /// Bumped after each commit (search results may have changed).
    pub changes: AtomicU64,
    epoch: AtomicU64,
    history: Mutex<History>,
    excludes: Excludes,
    names: Arc<index_svc::Shared>,
    wake: Wake,
}

impl Shared {
    #[cfg(test)]
    pub(crate) fn fixture(
        names: lucis_rover_index::store::Index,
        searcher: Searcher,
        phase: Phase,
    ) -> Arc<Self> {
        Self::fixture_with_names(index_svc::Shared::fixture(names), searcher, phase)
    }

    #[cfg(test)]
    pub(crate) fn fixture_with_names(
        names: Arc<index_svc::Shared>,
        searcher: Searcher,
        phase: Phase,
    ) -> Arc<Self> {
        let shared = Arc::new(Self::new(
            &Wanted {
                names,
                excludes: Vec::new(),
            },
            &Wake::new(|_| {}),
        ));
        shared.status().unwrap().searcher = Some(searcher);
        shared.set_phase(phase).unwrap();
        shared
    }

    #[cfg(test)]
    pub(crate) fn fixture_finish(
        &self,
        store: &mut lucis_rover_content::store::Store,
        changed: &[&Path],
    ) -> Result<(), String> {
        let mut paths = PendingPaths::default();
        for path in changed {
            worker::include_existing(&mut paths, path);
        }
        worker::finish(self, store, &mut paths, self.name_revision(), None)
    }

    fn new(wanted: &Wanted, wake: &Wake) -> Self {
        Self {
            status: Mutex::new(Status {
                searcher: None,
                phase: Phase::Starting,
                current: String::new(),
                completed: None,
            }),
            docs: AtomicU64::new(0),
            done: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            cancel: CancelToken::default(),
            changes: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            history: Mutex::new(History::default()),
            excludes: Excludes::new(&wanted.excludes),
            names: wanted.names.clone(),
            wake: wake.clone(),
        }
    }

    fn status(&self) -> Result<std::sync::MutexGuard<'_, Status>, String> {
        self.status.lock().map_err(|_| {
            self.cancel.cancel();
            "The content-index state lock is poisoned.".into()
        })
    }

    pub fn searcher(&self) -> Result<Option<Searcher>, String> {
        Ok(self.status()?.searcher.clone())
    }

    pub fn revision(&self) -> Revision {
        (
            self.epoch.load(Ordering::Relaxed),
            self.changes.load(Ordering::Relaxed),
        )
    }

    pub fn try_changes_since(
        &self,
        since: Revision,
        root: &Path,
    ) -> Result<Option<ChangedPaths>, String> {
        let _status = match self.status.try_lock() {
            Ok(status) => status,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                self.cancel.cancel();
                return Err("The content-index state lock is poisoned.".into());
            }
        };
        let paths = match self.history.try_lock() {
            Ok(history) => history.since(Some(since), self.revision()),
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err("The content-index revision-history lock is poisoned.".into());
            }
        };
        if paths.is_empty() {
            return Ok(Some(paths));
        }
        let Some(names) = self.names.try_read()? else {
            return Ok(None);
        };
        Ok(Some(
            if index_svc::scopes_are_lexical(&names, root, &paths) {
                paths
            } else {
                ChangedPaths::All
            },
        ))
    }

    fn publish_changes(&self, paths: PendingPaths) -> Result<(), String> {
        {
            let _status = self.status()?;
            let revision = change_log::next_revision(self.revision())?;
            self.history
                .lock()
                .map_err(|_| "The content-index revision-history lock is poisoned.")?
                .record(revision, paths);
            self.epoch.store(revision.0, Ordering::Relaxed);
            self.changes.store(revision.1, Ordering::Relaxed);
        }
        self.wake.request();
        Ok(())
    }

    pub fn phase(&self) -> Phase {
        self.status()
            .map(|status| {
                if status.phase == Phase::Ready
                    && (status.completed != Some(self.name_revision())
                        || self.names.phase() != index_svc::Phase::Ready
                        || self.names.note().is_some())
                {
                    Phase::Waiting
                } else {
                    status.phase.clone()
                }
            })
            .unwrap_or_else(Phase::Failed)
    }

    pub fn current(&self) -> Result<String, String> {
        Ok(self.status()?.current.clone())
    }

    /// Whether maintenance acknowledged the current name-index snapshot.
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        !self.stopped() && self.phase() == Phase::Ready
    }

    /// Whether `folder` is below an indexed drive and not excluded.
    pub fn covers(&self, folder: &Path) -> Result<bool, String> {
        if let Phase::Failed(error) = &self.status()?.phase {
            return Err(error.clone());
        }
        let p = index_svc::index_path(folder);
        let ex = &self.excludes;
        let included = !self.stopped()
            && !p.starts_with(r"\\")
            && !p
                .split('\\')
                .skip(1)
                .any(|seg| ex.names.contains(&seg.to_lowercase()))
            && !ex.excluded_path(&p.to_lowercase());
        if !included {
            return Ok(false);
        }
        self.names.read().map(|index| {
            index
                .lookup(&p)
                .is_some_and(|id| index.rec(id).flags & F_DIR != 0)
        })
    }

    fn set_phase(&self, phase: Phase) -> Result<(), String> {
        {
            let mut status = self.status()?;
            status.completed = (phase == Phase::Ready).then(|| self.name_revision());
            status.phase = phase;
        }
        self.wake.request();
        Ok(())
    }

    fn name_revision(&self) -> NameRevision {
        (
            self.names.epoch.load(Ordering::Relaxed),
            self.names.changes.load(Ordering::Relaxed),
        )
    }

    fn fail(&self, error: String) -> Result<(), String> {
        self.cancel.cancel();
        self.status()?.phase = Phase::Failed(error);
        Ok(())
    }

    fn stopped(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn nap(&self, duration: Duration) {
        let end = Instant::now() + duration;
        while !self.stopped() && Instant::now() < end {
            thread::sleep(Duration::from_millis(100));
        }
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

struct Wanted {
    names: Arc<index_svc::Shared>,
    excludes: Vec<String>,
}

struct Running {
    task: Task<Result<(), String>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
pub(crate) struct ContentService {
    shared: Option<Arc<Shared>>,
    running: Option<Running>,
    wanted: Option<Wanted>,
    attempted: bool,
    rebuild: bool,
}

impl ContentService {
    /// Starts or stops content indexing to match the settings.
    pub fn configure(
        &mut self,
        enabled: bool,
        names: Option<&Arc<index_svc::Shared>>,
        excludes: &[String],
        wake: &Wake,
    ) -> Vec<String> {
        self.configure_using(enabled, names, excludes, wake, worker::run)
    }

    fn configure_using(
        &mut self,
        enabled: bool,
        names: Option<&Arc<index_svc::Shared>>,
        excludes: &[String],
        wake: &Wake,
        run: impl FnOnce(Arc<Shared>, bool) -> Result<(), String> + Send + 'static,
    ) -> Vec<String> {
        let want = enabled.then_some(names).flatten();
        let same = match (&self.wanted, want) {
            (None, None) => true,
            (Some(wanted), Some(names)) => {
                Arc::ptr_eq(&wanted.names, names) && wanted.excludes == excludes
            }
            _ => false,
        };
        if !same {
            self.retire();
            self.wanted = want.map(|names| Wanted {
                names: names.clone(),
                excludes: excludes.to_vec(),
            });
            self.attempted = false;
        }
        let mut notices = Vec::new();
        if let Some(outcome) = self
            .running
            .as_mut()
            .and_then(|running| running.task.try_take())
            && let Some(running) = self.running.take()
        {
            let failure = match outcome {
                Err(error) => Some(error.to_string()),
                Ok(Err(error)) => Some(error),
                Ok(Ok(())) => match running.shared.phase() {
                    Phase::Failed(error) => Some(error),
                    _ if self.shared.is_some() => {
                        Some("The content-index worker stopped unexpectedly.".into())
                    }
                    _ => None,
                },
            };
            if let Some(mut error) = failure {
                if let Phase::Failed(specific) = running.shared.phase()
                    && specific != error
                {
                    error = format!("{specific}\n{error}");
                }
                if let Err(status_error) = running.shared.fail(error.clone())
                    && status_error != error
                {
                    notices.push(status_error);
                }
                notices.push(error);
            }
        }
        if self.running.is_none()
            && !self.attempted
            && let Some(wanted) = &self.wanted
        {
            self.attempted = true;
            let shared = Arc::new(Shared::new(wanted, wake));
            let input = shared.clone();
            let rebuild = std::mem::take(&mut self.rebuild);
            match tasks::spawn("content-index", wake, shared.cancel.clone(), move || {
                let result = run(input.clone(), rebuild);
                if let Err(error) = &result
                    && let Err(status_error) = input.fail(error.clone())
                    && status_error != *error
                {
                    return Err(format!("{error}\n{status_error}"));
                }
                result
            }) {
                Ok(task) => {
                    self.running = Some(Running {
                        task,
                        shared: shared.clone(),
                    });
                }
                Err(error) => {
                    let message = error.to_string();
                    if let Err(error) = shared.fail(message.clone()) {
                        notices.push(error);
                    }
                    notices.push(message);
                }
            }
            self.shared = Some(shared);
        }
        notices
    }

    pub fn shared(&self) -> Option<&Arc<Shared>> {
        self.shared.as_ref()
    }

    /// Forgets the index and reads every file again.
    pub fn rebuild(&mut self) {
        if let Some(shared) = &self.shared {
            shared.wake.request();
        }
        self.retire();
        self.rebuild = true;
        self.attempted = false;
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    fn retire(&mut self) {
        if let Some(running) = &self.running {
            running.task.cancel();
        }
        self.shared = None;
    }

    pub fn shutdown(&mut self) {
        self.retire();
        self.wanted = None;
        self.rebuild = false;
    }
}

impl Drop for ContentService {
    fn drop(&mut self) {
        self.shutdown();
    }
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

#[cfg(test)]
mod tests;
