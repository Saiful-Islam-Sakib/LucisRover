use super::*;
use crate::services::documents::{self, TextPolicy};
use lucis_rover_content::store::{Stamp, Store};
use lucis_rover_index::store::{F_DELETED, F_REPARSE, F_SYSTEM, UNKNOWN_SIZE};
use std::panic::{AssertUnwindSafe, catch_unwind};

const COMMIT_EVERY: Duration = Duration::from_secs(15);
const COMMIT_FILES: usize = 400;
const DIFF_GAP: Duration = Duration::from_secs(10);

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
    shared.status()?.searcher = Some(store.reader());
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    shared.set_phase(Phase::Waiting)?;
    if rebuild {
        shared.docs.store(0, Ordering::Relaxed);
        shared.changes.fetch_add(1, Ordering::Relaxed);
    }
    let mut seen: Option<(u64, u64, u64)> = None;
    let mut last_diff: Option<Instant> = None;
    while !shared.stopped() {
        let names = &shared.names;
        let ready = !matches!(names.phase(), index_svc::Phase::Loading);
        let now = (
            names.epoch.load(Ordering::Relaxed),
            names.changes.load(Ordering::Relaxed),
            shared.changes.load(Ordering::Relaxed),
        );
        let due = last_diff.is_none_or(|t| t.elapsed() >= DIFF_GAP);
        if !ready || names.read()?.is_empty() || seen == Some(now) || !due {
            shared.nap(Duration::from_millis(500));
            continue;
        }
        seen = Some(now);
        last_diff = Some(Instant::now());
        let (work, gone) = diff(shared, store, &shared.excludes)?;
        if shared.stopped() {
            break;
        }
        for key in gone {
            store.remove(&key).map_err(|error| {
                format!("Couldn't remove {key} from the content index: {error}")
            })?;
        }
        if work.is_empty() {
            finish(shared, store)?;
            continue;
        }
        shared.set_phase(Phase::Indexing)?;
        shared.done.store(0, Ordering::Relaxed);
        shared.queued.store(work.len(), Ordering::Relaxed);
        let mut last_commit = Instant::now();
        for (path, _) in work {
            if shared.stopped() {
                break;
            }
            shared.status()?.current = path.clone();
            let p = Path::new(&path);
            let document = match documents::read(p, TextPolicy::Document, shared.cancel.flag()) {
                Ok(document) => document,
                Err(_) if shared.stopped() => break,
                Err(error) => {
                    return Err(format!(
                        "Couldn't read {path} for the content index: {error}"
                    ));
                }
            };
            let stamp = stamp_of(&document.metadata);
            let text = document.contents.into_text();
            store
                .put(&path, stamp, text.as_deref())
                .map_err(|error| format!("Couldn't update {path} in the content index: {error}"))?;
            shared.done.fetch_add(1, Ordering::Relaxed);
            if store.pending() >= COMMIT_FILES || last_commit.elapsed() >= COMMIT_EVERY {
                commit(shared, store)?;
                last_commit = Instant::now();
            }
        }
        finish(shared, store)?;
    }
    commit(shared, store)
}

pub(super) fn finish(shared: &Shared, store: &mut Store) -> Result<(), String> {
    commit(shared, store)?;
    shared.status()?.current.clear();
    if !shared.stopped() {
        shared.set_phase(Phase::Ready)?;
    }
    Ok(())
}

fn commit(shared: &Shared, store: &mut Store) -> Result<(), String> {
    if store.pending() == 0 {
        return Ok(());
    }
    if let Err(error) = store.commit() {
        let message = format!("Couldn't save the content index: {error}");
        shared.fail(message.clone())?;
        return Err(message);
    }
    shared.docs.store(store.reader().docs(), Ordering::Relaxed);
    shared.changes.fetch_add(1, Ordering::Relaxed);
    shared.wake.request();
    Ok(())
}

pub(super) fn stamp_of(m: &std::fs::Metadata) -> Stamp {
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

type Work = (Vec<(String, Stamp)>, Vec<String>);

fn diff(shared: &Shared, store: &Store, ex: &Excludes) -> Result<Work, String> {
    let ix = shared.names.read()?;
    let mut live: HashSet<String> = HashSet::new();
    let mut work: Vec<(String, Stamp)> = Vec::new();
    let mut stack: Vec<(u32, String)> = ix
        .roots()
        .iter()
        .map(|&r| (r, ix.name(r).to_owned()))
        .collect();
    while let Some((dir, path)) = stack.pop() {
        if shared.stopped() {
            return Ok((Vec::new(), Vec::new()));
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
    Ok((work, gone))
}
