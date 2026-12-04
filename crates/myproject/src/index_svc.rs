//! Keeps the instant-search index of all fixed drives: loads the on-disk cache so search works
//! right away, rebuilds it in the background at low priority, and follows changes through
//! file-system notifications (rescanning just the folders that changed).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use myproject_index::{
    query::Query,
    store::{Index, SortBy, Visibility},
};
use notify::{RecursiveMode, Watcher};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Phase {
    Loading,
    /// Searchable (possibly stale cache) while a fresh index is built.
    Scanning,
    /// Searchable; a background refresh of the cached index is running.
    Refreshing,
    Ready,
    Failed(String),
}

pub(crate) struct Shared {
    index: RwLock<Index>,
    /// Bumped whenever the whole index is replaced (record ids change).
    pub epoch: AtomicU64,
    /// Bumped after each batch of folder rescans (results may have changed).
    pub changes: AtomicU64,
    pub progress: AtomicUsize,
    phase: Mutex<Phase>,
    note: Mutex<Option<String>>,
    stop: AtomicBool,
    dirty: Mutex<HashSet<PathBuf>>,
    /// Folders changed while a rebuild runs; replayed on the new index.
    replay: Mutex<Option<HashSet<PathBuf>>>,
    overflow: AtomicBool,
    repaint: egui::Context,
}

impl Shared {
    pub fn read(&self) -> std::sync::RwLockReadGuard<'_, Index> {
        self.index.read().unwrap_or_else(|e| e.into_inner())
    }

    /// For the UI thread, which mustn't wait while a large change is being applied.
    pub fn try_read(&self) -> Option<std::sync::RwLockReadGuard<'_, Index>> {
        match self.index.try_read() {
            Ok(g) => Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Index> {
        self.index.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap().clone()
    }

    pub fn note(&self) -> Option<String> {
        self.note.lock().unwrap().clone()
    }

    fn set_phase(&self, p: Phase) {
        *self.phase.lock().unwrap() = p;
        self.repaint.request_repaint();
    }

    fn swap(&self, fresh: Index) {
        *self.write() = fresh;
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.repaint.request_repaint();
    }

    fn mark_dirty(&self, dir: PathBuf) {
        if let Some(r) = self.replay.lock().unwrap().as_mut() {
            r.insert(dir.clone());
        }
        self.dirty.lock().unwrap().insert(dir);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Sleeps up to `d`, waking early on stop.
    fn nap(&self, d: Duration) {
        let end = Instant::now() + d;
        while !self.stopped() && Instant::now() < end {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[derive(Default)]
pub(crate) struct IndexService {
    shared: Option<Arc<Shared>>,
    admin: bool,
}

pub(crate) struct SearchDone {
    pub epoch: u64,
    pub ids: Vec<u32>,
    pub elapsed: Duration,
}

impl IndexService {
    /// Starts or stops indexing to match the settings.
    pub fn configure(&mut self, enabled: bool, admin: bool, ctx: &egui::Context) {
        self.admin = admin;
        match (&self.shared, enabled) {
            (Some(_), true) | (None, false) => {}
            (Some(s), false) => {
                s.stop.store(true, Ordering::Relaxed);
                self.shared = None;
            }
            (None, true) => {
                let shared = Arc::new(Shared {
                    index: RwLock::new(Index::new()),
                    epoch: AtomicU64::new(0),
                    changes: AtomicU64::new(0),
                    progress: AtomicUsize::new(0),
                    phase: Mutex::new(Phase::Loading),
                    note: Mutex::new(None),
                    stop: AtomicBool::new(false),
                    dirty: Mutex::new(HashSet::new()),
                    replay: Mutex::new(None),
                    overflow: AtomicBool::new(false),
                    repaint: ctx.clone(),
                });
                let s = shared.clone();
                thread::Builder::new()
                    .name("index".into())
                    .spawn(move || run(s, admin))
                    .ok();
                self.shared = Some(shared);
            }
        }
    }

    pub fn shared(&self) -> Option<&Arc<Shared>> {
        self.shared.as_ref()
    }

    /// Runs `q` on a background thread and calls `done` with the sorted result ids.
    #[allow(clippy::too_many_arguments)]
    pub fn search(
        &self,
        q: Query,
        scope: Option<PathBuf>,
        vis: Visibility,
        sort: (SortBy, bool),
        cancel: Arc<AtomicBool>,
        done: impl FnOnce(Result<SearchDone, String>) + Send + 'static,
    ) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        thread::spawn(move || {
            let start = Instant::now();
            let ix = shared.read();
            let epoch = shared.epoch.load(Ordering::Relaxed);
            let scope_id = match &scope {
                None => None,
                Some(p) => match ix.lookup(&index_path(p)) {
                    Some(id) => Some(id),
                    None => {
                        return done(Err(format!(
                            "{} isn't in the index (only local fixed drives are).",
                            p.display()
                        )));
                    }
                },
            };
            let Some(mut ids) = ix.search(&q, scope_id, vis, &cancel) else {
                return;
            };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            ix.sort(&mut ids, sort.0, sort.1);
            drop(ix);
            if !cancel.load(Ordering::Relaxed) {
                done(Ok(SearchDone {
                    epoch,
                    ids,
                    elapsed: start.elapsed(),
                }));
            }
        });
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// A path as the index spells it: no `\\?\` prefix, no trailing separator.
pub(crate) fn index_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_owned()
}

/// The folders to index: `MYPROJECT_INDEX_ROOTS` (`;`-separated, for tests) or all fixed drives.
fn roots() -> Vec<PathBuf> {
    if let Some(r) = std::env::var_os("MYPROJECT_INDEX_ROOTS") {
        return r
            .to_string_lossy()
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| {
                let p = std::fs::canonicalize(s).unwrap_or_else(|_| PathBuf::from(s));
                PathBuf::from(index_path(&p) + "\\")
            })
            .collect();
    }
    myproject_index::walk::fixed_drives()
        .into_iter()
        .map(|d| PathBuf::from(format!("{d}:\\")))
        .collect()
}

fn cache_file() -> Option<PathBuf> {
    let dir = if std::env::var_os("MYPROJECT_CONFIG_DIR").is_some() {
        crate::session::Session::dir()?
    } else {
        dirs::data_local_dir()?.join("myProject")
    };
    Some(dir.join("index.bin"))
}

fn save(shared: &Shared) {
    let Some(file) = cache_file() else { return };
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
    if let Err(e) = myproject_index::cache::save(&shared.read(), &file) {
        *shared.note.lock().unwrap() = Some(format!("Couldn't save the index: {e}"));
    }
}

const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);
const REBUILD_DELAY: Duration = Duration::from_secs(20);

fn run(shared: Arc<Shared>, admin: bool) {
    let roots = roots();
    let cached = cache_file().and_then(|f| myproject_index::cache::load(&f).ok());
    let have_cache = cached.is_some();
    if let Some(ix) = cached {
        shared.progress.store(ix.live(), Ordering::Relaxed);
        shared.swap(ix);
    }
    shared.set_phase(if have_cache {
        Phase::Refreshing
    } else {
        Phase::Scanning
    });
    let _watchers = watch(&shared, &roots);

    if !have_cache && admin && fast_first_index(&shared, &roots) {
        shared.set_phase(Phase::Refreshing);
    }
    // With a cached index, let the app finish starting before re-reading the drives.
    let mut build_at = Some(
        Instant::now()
            + if have_cache {
                REBUILD_DELAY
            } else {
                Duration::ZERO
            },
    );
    let mut build = None;
    let mut last_save = Instant::now();
    let mut saved_changes = shared.changes.load(Ordering::Relaxed);
    while !shared.stopped() {
        if build_at.is_some_and(|at| Instant::now() >= at) {
            build_at = None;
            build = Some(start_build(&shared, roots.clone()));
        }
        shared.nap(Duration::from_secs(1));
        if build.as_ref().is_some_and(|b| b.is_finished()) {
            match build.take().and_then(|b| b.join().ok()).flatten() {
                Some(fresh) => {
                    let replay = shared.replay.lock().unwrap().take().unwrap_or_default();
                    shared.swap(fresh);
                    shared.dirty.lock().unwrap().extend(replay);
                    apply_dirty(&shared);
                    shared
                        .progress
                        .store(shared.read().live(), Ordering::Relaxed);
                    shared.set_phase(Phase::Ready);
                    save(&shared);
                    last_save = Instant::now();
                    saved_changes = shared.changes.load(Ordering::Relaxed);
                }
                None if shared.stopped() => return,
                None => shared.set_phase(Phase::Failed("Indexing stopped unexpectedly.".into())),
            }
        }
        if build.is_none() && build_at.is_none() && shared.overflow.swap(false, Ordering::Relaxed) {
            shared.set_phase(Phase::Refreshing);
            build = Some(start_build(&shared, roots.clone()));
        }
        apply_dirty(&shared);
        let changes = shared.changes.load(Ordering::Relaxed);
        if build.is_none() && changes != saved_changes && last_save.elapsed() >= SAVE_EVERY {
            save(&shared);
            last_save = Instant::now();
            saved_changes = changes;
        }
    }
    if build.is_none() && shared.changes.load(Ordering::Relaxed) != saved_changes {
        save(&shared);
    }
}

fn start_build(shared: &Arc<Shared>, roots: Vec<PathBuf>) -> thread::JoinHandle<Option<Index>> {
    *shared.replay.lock().unwrap() = Some(HashSet::new());
    let s = shared.clone();
    thread::spawn(move || {
        let progress = AtomicUsize::new(0);
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) {
                    if s.stopped() {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    if s.phase() == Phase::Scanning {
                        s.progress
                            .store(progress.load(Ordering::Relaxed), Ordering::Relaxed);
                    }
                    s.repaint.request_repaint_after(Duration::from_millis(500));
                    thread::sleep(Duration::from_millis(250));
                }
            });
            let r = myproject_index::walk::build(&roots, &progress, &cancel);
            cancel.store(true, Ordering::Relaxed);
            r
        })
    })
}

/// First run with administrator mode: names from the NTFS file tables in seconds, so search
/// works long before the folder walk (which adds sizes and dates) finishes.
fn fast_first_index(shared: &Shared, roots: &[PathBuf]) -> bool {
    let drives: Vec<char> = roots
        .iter()
        .filter_map(|r| {
            let s = r.to_string_lossy();
            let mut c = s.chars();
            let d = c.next()?.to_ascii_uppercase();
            (d.is_ascii_alphabetic() && c.as_str() == ":\\").then_some(d)
        })
        .collect();
    if drives.is_empty() {
        return false;
    }
    match crate::winhelper::index_volumes(&drives) {
        Ok(volumes) => {
            let mut ix = Index::new();
            for (d, records) in volumes {
                myproject_index::ntfs::add_volume(&mut ix, &format!("{d}:"), records);
            }
            shared.progress.store(ix.live(), Ordering::Relaxed);
            shared.swap(ix);
            true
        }
        Err(e) => {
            *shared.note.lock().unwrap() = Some(format!("Fast indexing unavailable: {e}"));
            false
        }
    }
}

fn watch(shared: &Arc<Shared>, roots: &[PathBuf]) -> Vec<notify::RecommendedWatcher> {
    roots
        .iter()
        .filter_map(|root| {
            let s = Arc::downgrade(shared);
            let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                let Some(s) = s.upgrade() else { return };
                match res {
                    Ok(ev) => {
                        if ev.need_rescan() {
                            s.overflow.store(true, Ordering::Relaxed);
                        }
                        for p in ev.paths {
                            if let Some(parent) = p.parent() {
                                s.mark_dirty(parent.to_path_buf());
                            }
                        }
                    }
                    Err(_) => s.overflow.store(true, Ordering::Relaxed),
                }
            })
            .ok()?;
            w.watch(root, RecursiveMode::Recursive).ok()?;
            Some(w)
        })
        .collect()
}

/// Rescans the folders that changed. Folders are read without holding the index lock.
fn apply_dirty(shared: &Shared) {
    let dirs: Vec<PathBuf> = shared.dirty.lock().unwrap().drain().collect();
    if dirs.is_empty() {
        return;
    }
    let mut pending = dirs;
    let mut rounds = 0;
    while !pending.is_empty() && rounds < 64 {
        rounds += 1;
        let mut retry = Vec::new();
        let reads: Vec<_> = pending
            .into_iter()
            .map(|d| {
                let entries = myproject_index::walk::read_entries(&d);
                (d, entries)
            })
            .collect();
        let mut ix = shared.write();
        for (dir, entries) in reads {
            let Some(id) = ix.lookup(&index_path(&dir)) else {
                // A folder the index doesn't know yet: rescan its parent instead.
                if let Some(parent) = dir.parent() {
                    retry.push(parent.to_path_buf());
                }
                continue;
            };
            match entries {
                Ok(entries) => {
                    let new_dirs = ix.rescan_dir(id, &entries);
                    let starts = new_dirs
                        .into_iter()
                        .map(|c| (c, PathBuf::from(ix.path(c) + "\\")))
                        .collect();
                    myproject_index::walk::walk_into(
                        &mut ix,
                        starts,
                        &AtomicUsize::new(0),
                        &shared.stop,
                    );
                }
                // Gone: the parent's rescan removes it.
                Err(_) => {
                    if let Some(parent) = dir.parent() {
                        retry.push(parent.to_path_buf());
                    }
                }
            }
        }
        drop(ix);
        retry.sort();
        retry.dedup();
        pending = retry;
    }
    shared
        .progress
        .store(shared.read().live(), Ordering::Relaxed);
    shared.changes.fetch_add(1, Ordering::Relaxed);
    shared.repaint.request_repaint();
}
