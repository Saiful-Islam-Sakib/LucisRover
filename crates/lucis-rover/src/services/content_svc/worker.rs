use super::*;
use crate::services::documents::{self, ReadErrors, TextPolicy};
use lucis_rover_content::store::{Access, Stamp, Store};
use lucis_rover_index::store::{F_DELETED, F_REPARSE, F_SYSTEM, UNKNOWN_SIZE};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
};

const COMMIT_EVERY: Duration = Duration::from_secs(15);
const COMMIT_FILES: usize = 400;
const DIFF_GAP: Duration = Duration::from_secs(10);
/// How often a read-only process reloads the index and tries to take over writing.
const READ_ONLY_RETRY: Duration = Duration::from_secs(2);

pub(super) fn run(shared: Arc<Shared>, rebuild: bool) -> Result<(), String> {
    let dir = crate::platform::dirs::AppDirs::discover()
        .cache
        .ok_or_else(|| "No folder for the content index.".to_owned())?
        .join(format!(
            "content-v{}",
            lucis_rover_content::store::CACHE_VERSION
        ));
    run_at(&shared, &dir, rebuild)
}

pub(super) fn run_at(shared: &Shared, dir: &Path, rebuild: bool) -> Result<(), String> {
    lucis_rover_index::walk::background_priority();
    let mut store = if rebuild {
        Store::rebuild(dir)
    } else {
        Store::open(dir)
    }
    .map_err(|error| {
        format!("Couldn't open the content index (cache files were preserved): {error}")
    })?;
    // Drain the writer even if a progress/wake callback unwinds out of maintenance.
    let result = catch_unwind(AssertUnwindSafe(|| maintain(shared, &mut store, rebuild)))
        .unwrap_or_else(|payload| {
            Err(format!(
                "Content indexing panicked: {}",
                tasks::panic_message(payload)
            ))
        });
    if let Err(error) = &result
        && let Err(status_error) = shared.fail(error.clone())
    {
        eprintln!("{error}\n{status_error}");
    }
    let closing = store
        .close()
        .map_err(|error| format!("Couldn't close the content-index writer: {error}"));
    match (result, closing) {
        (Err(error), Err(closing)) => Err(format!("{error}\n{closing}")),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn maintain(shared: &Shared, store: &mut Store, rebuild: bool) -> Result<(), String> {
    let mut paths = PendingPaths::default();
    shared.status()?.searcher = Some(store.reader());
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    shared.set_phase(Phase::Waiting)?;
    if rebuild {
        shared.docs.store(0, Ordering::Relaxed);
        paths.invalidate_all();
        shared.publish_changes(std::mem::take(&mut paths))?;
    }
    let mut seen = None;
    let mut last_diff: Option<Instant> = None;
    let mut retry = false;
    while !shared.stopped() {
        let access = store
            .acquire()
            .map_err(|error| format!("Couldn't open the content-index writer: {error}"))?;
        if let Access::ReadOnly { changed } = access {
            if changed {
                shared.docs.store(store.reader().docs(), Ordering::Relaxed);
                paths.invalidate_all();
                shared.publish_changes(std::mem::take(&mut paths))?;
            }
            if shared.phase() != Phase::Elsewhere {
                shared.set_phase(Phase::Elsewhere)?;
            }
            // After taking over, compare the files again: the other process indexed them.
            seen = None;
            shared.nap(READ_ONLY_RETRY);
            continue;
        }
        let names = &shared.names;
        if let index_svc::Phase::Failed(error) = names.phase() {
            let mut errors = ReadErrors::default();
            errors.record(Path::new("file-name index"), error);
            if let Err(message) = errors.into_result() {
                let phase = Phase::Partial(message);
                if shared.phase() != phase {
                    shared.set_phase(phase)?;
                }
            }
            shared.nap(Duration::from_millis(500));
            continue;
        }
        let ready = names.phase() == index_svc::Phase::Ready;
        let now = shared.name_revision();
        let due = last_diff.is_none_or(|t| t.elapsed() >= DIFF_GAP);
        if !ready || names.read()?.is_empty() {
            if shared.phase() != Phase::Waiting {
                shared.set_phase(Phase::Waiting)?;
            }
            shared.nap(Duration::from_millis(500));
            continue;
        }
        if (seen == Some(now) && !retry) || !due {
            shared.nap(Duration::from_millis(500));
            continue;
        }
        last_diff = Some(Instant::now());
        let work = diff(shared, store, &shared.excludes, seen)?;
        seen = Some(work.revision);
        if shared.stopped() {
            break;
        }
        let invalidated = !work.stale.is_empty();
        for key in work.gone {
            store.remove(&key).map_err(|error| {
                format!("Couldn't remove {key} from the content index: {error}")
            })?;
            paths.insert(key.into());
        }
        for key in work.stale {
            store.remove(&key).map_err(|error| {
                format!("Couldn't remove {key} from the content index: {error}")
            })?;
            include_existing(&mut paths, Path::new(&key));
        }
        // A stopped/failed read must not leave a same-stamp body valid across restart.
        if invalidated {
            commit(shared, store, &mut paths)?;
        }
        let mut errors = ReadErrors::default();
        if let Some(note) = names.note() {
            errors.record(Path::new("file-name index"), note);
        }
        if !work.files.is_empty() {
            shared.set_phase(Phase::Indexing)?;
        }
        shared.done.store(0, Ordering::Relaxed);
        shared.queued.store(work.files.len(), Ordering::Relaxed);
        let mut last_commit = Instant::now();
        for (path, _) in work.files {
            if shared.stopped() {
                break;
            }
            shared.status()?.current = path.clone();
            let p = Path::new(&path);
            let document = documents::read(p, TextPolicy::Document, shared.cancel.flag()).and_then(
                |document| {
                    let stamp = stamp_of(&document.metadata)?;
                    Ok((document, stamp))
                },
            );
            match document {
                Ok((document, stamp)) => {
                    if document.single_link {
                        paths.insert(p.to_path_buf());
                    } else {
                        paths.invalidate_all();
                    }
                    let text = document.contents.into_text();
                    store.put(&path, stamp, text.as_deref()).map_err(|error| {
                        format!("Couldn't update {path} in the content index: {error}")
                    })?;
                }
                Err(_) if shared.stopped() => break,
                Err(error) => {
                    errors.record(p, error);
                    let key = path.to_lowercase();
                    if store.state.contains_key(&key) {
                        store.remove(&key).map_err(|error| {
                            format!("Couldn't invalidate {path} in the content index: {error}")
                        })?;
                        paths.invalidate_all();
                    }
                }
            }
            shared.done.fetch_add(1, Ordering::Relaxed);
            if store.pending() >= COMMIT_FILES || last_commit.elapsed() >= COMMIT_EVERY {
                commit(shared, store, &mut paths)?;
                last_commit = Instant::now();
            }
        }
        let error = errors.into_result().err();
        retry = error.is_some();
        finish(shared, store, &mut paths, work.revision, error.as_deref())?;
    }
    commit(shared, store, &mut paths)
}

pub(super) fn include_existing(paths: &mut PendingPaths, path: &Path) {
    use std::os::windows::fs::MetadataExt;

    let ordinary =
        lucis_rover_platform::fs::FileReference::open(path).and_then(|file| {
            let metadata = file.metadata()?;
            Ok(metadata.is_file()
                && metadata.file_attributes() & 0x400 == 0
                && file.link_count()? == 1)
        });
    match ordinary {
        Ok(true) => {
            paths.insert(path.to_path_buf());
        }
        Ok(false) => paths.invalidate_all(),
        Err(error) => {
            eprintln!(
                "Content-change scope unavailable for {}: {error}; rechecking all live content queries.",
                path.display()
            );
            paths.invalidate_all();
        }
    }
}

pub(super) fn finish(
    shared: &Shared,
    store: &mut Store,
    paths: &mut PendingPaths,
    revision: NameRevision,
    error: Option<&str>,
) -> Result<(), String> {
    commit(shared, store, paths)?;
    {
        let mut status = shared.status()?;
        status.current.clear();
        if !shared.stopped() {
            status.completed = Some(revision);
            status.phase = error.map_or(Phase::Ready, |error| Phase::Partial(error.to_owned()));
        }
    }
    shared.wake.request();
    Ok(())
}

fn commit(shared: &Shared, store: &mut Store, paths: &mut PendingPaths) -> Result<(), String> {
    if store.pending() == 0 {
        return Ok(());
    }
    if let Err(error) = store.commit() {
        let message = format!("Couldn't save the content index: {error}");
        shared.fail(message.clone())?;
        return Err(message);
    }
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    if paths.is_empty() {
        paths.invalidate_all();
    }
    shared.publish_changes(std::mem::take(paths))?;
    Ok(())
}

pub(super) fn stamp_of(m: &std::fs::Metadata) -> io::Result<Stamp> {
    let duration = m
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("The file modification time predates the cache time range: {error}"),
            )
        })?;
    let mtime = u32::try_from(duration.as_secs()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "The file modification time exceeds the cache time range",
        )
    })?;
    Ok(Stamp {
        mtime,
        size: m.len(),
    })
}

struct Work {
    revision: NameRevision,
    files: Vec<(String, Stamp)>,
    gone: Vec<String>,
    stale: Vec<String>,
}

enum Recheck {
    All,
    Paths(HashSet<String>),
}

impl Recheck {
    fn new(paths: index_svc::ChangedPaths) -> Self {
        match paths {
            index_svc::ChangedPaths::All => Self::All,
            index_svc::ChangedPaths::Paths(paths) => {
                let mut keys = HashSet::new();
                for path in paths {
                    if path.to_str().is_none() {
                        return Self::All;
                    }
                    keys.insert(index_svc::index_path(&path).to_lowercase());
                }
                Self::Paths(keys)
            }
        }
    }

    fn affects(&self, lower: &str) -> bool {
        let Self::Paths(paths) = self else {
            return true;
        };
        let mut ancestor = lower.trim_end_matches('\\');
        loop {
            if paths.contains(ancestor) {
                return true;
            }
            let Some(at) = ancestor.rfind('\\') else {
                return false;
            };
            ancestor = &ancestor[..at];
        }
    }
}

fn diff(
    shared: &Shared,
    store: &Store,
    ex: &Excludes,
    since: Option<NameRevision>,
) -> Result<Work, String> {
    let snapshot = shared.names.read_changes(since)?;
    let ix = snapshot.index;
    let revision = snapshot.revision;
    let recheck = Recheck::new(snapshot.paths);
    let mut live: HashSet<String> = HashSet::new();
    let mut work: Vec<(String, Stamp)> = Vec::new();
    let mut stale = Vec::new();
    let mut stack: Vec<(u32, String)> = ix
        .roots()
        .iter()
        .map(|&r| (r, ix.name(r).to_owned()))
        .collect();
    while let Some((dir, path)) = stack.pop() {
        if shared.stopped() {
            return Ok(Work {
                revision,
                files: Vec::new(),
                gone: Vec::new(),
                stale: Vec::new(),
            });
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
            let forced = recheck.affects(&key);
            if forced && store.state.contains_key(&key) {
                stale.push(key.clone());
            }
            let changed = match store.state.get(&key) {
                None => true,
                Some(_) if forced || r.mtime == 0 || r.size == UNKNOWN_SIZE => true,
                Some(old) => *old != stamp,
            };
            if changed {
                work.push((full, stamp));
            }
            live.insert(key);
        }
    }
    let gone = if shared.names.phase() == index_svc::Phase::Ready && shared.names.note().is_none() {
        store
            .state
            .keys()
            .filter(|k| !live.contains(*k))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    drop(ix);
    work.sort_by_key(|a| std::cmp::Reverse(a.1.mtime));
    Ok(Work {
        revision,
        files: work,
        gone,
        stale,
    })
}
