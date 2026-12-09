use super::*;
use notify::{RecursiveMode, Watcher};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    thread::Scope,
};

const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);
const REBUILD_DELAY: Duration = Duration::from_secs(20);

pub(super) fn run(shared: Arc<Shared>, admin: bool) -> Result<(), String> {
    let cache = crate::platform::dirs::AppDirs::discover()
        .cache
        .map(|directory| directory.join("index.bin"));
    run_at(shared, admin, roots(), cache)
}

fn roots() -> Vec<PathBuf> {
    if let Some(roots) = std::env::var_os("LUCIS_ROVER_INDEX_ROOTS") {
        return roots
            .to_string_lossy()
            .split(';')
            .filter(|root| !root.is_empty())
            .map(|root| {
                let path = std::fs::canonicalize(root).unwrap_or_else(|_| PathBuf::from(root));
                PathBuf::from(index_path(&path) + "\\")
            })
            .collect();
    }
    lucis_rover_index::walk::fixed_drives()
        .into_iter()
        .map(|drive| PathBuf::from(format!("{drive}:\\")))
        .collect()
}

struct StopOnDrop(CancelToken);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(super) fn run_at(
    shared: Arc<Shared>,
    admin: bool,
    roots: Vec<PathBuf>,
    cache: Option<PathBuf>,
) -> Result<(), String> {
    lucis_rover_index::walk::background_priority();
    let cached = match &cache {
        Some(path) => match lucis_rover_index::cache::load(path) {
            Ok(index) => Some(index),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                shared.set_note(format!(
                    "Couldn't load the previous file-name index at {}: {error}",
                    path.display()
                ))?;
                None
            }
        },
        None => {
            shared.set_note("No cache folder is available for the file-name index.".into())?;
            None
        }
    };
    let have_cache = cached.is_some();
    if let Some(index) = cached {
        shared.progress.store(index.live(), Ordering::Relaxed);
        shared.swap(index)?;
    }
    shared.set_phase(if have_cache {
        Phase::Refreshing
    } else {
        Phase::Scanning
    })?;
    let _watchers = watch(&shared, &roots)?;
    if !have_cache && admin && fast_first_index(&shared, &roots)? {
        shared.set_phase(Phase::Refreshing)?;
    }
    thread::scope(|scope| {
        // Cancel before scoped children are joined, including during unwinding.
        let _stop = StopOnDrop(shared.cancel.clone());
        maintain(scope, &shared, &roots, cache.as_deref(), have_cache)
    })
}

fn maintain<'scope>(
    scope: &'scope Scope<'scope, '_>,
    shared: &Arc<Shared>,
    roots: &[PathBuf],
    cache: Option<&Path>,
    have_cache: bool,
) -> Result<(), String> {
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
    let result = (|| {
        while !shared.stopped() {
            if build_at.is_some_and(|at| Instant::now() >= at) {
                build_at = None;
                build = Some(start_build(scope, shared, roots.to_vec())?);
            }
            if build.is_some() {
                shared.wake.request_after(Duration::from_millis(500));
            }
            shared.nap(if build.is_some() {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(1)
            });
            if build.as_ref().is_some_and(|build| build.is_finished())
                && let Some(build) = build.take()
            {
                let fresh = join_build(build)?;
                if shared.stopped() {
                    return Ok(());
                }
                let fresh = fresh.ok_or("File-name indexing stopped unexpectedly.")?;
                let replay = shared
                    .replay
                    .lock()
                    .map_err(|_| "The file-name index replay lock is poisoned.")?
                    .take()
                    .unwrap_or_default();
                if let Some(note) = fresh.issues.note() {
                    shared.set_note(note)?;
                }
                shared.swap(fresh.index)?;
                shared
                    .dirty
                    .lock()
                    .map_err(|_| "The file-name index change lock is poisoned.")?
                    .extend(replay);
                apply_dirty(shared)?;
                shared
                    .progress
                    .store(shared.read()?.live(), Ordering::Relaxed);
                shared.set_phase(Phase::Ready)?;
                save(shared, cache)?;
                last_save = Instant::now();
                saved_changes = shared.changes.load(Ordering::Relaxed);
            }
            if build.is_none()
                && build_at.is_none()
                && shared.overflow.swap(false, Ordering::Relaxed)
            {
                shared.set_phase(Phase::Refreshing)?;
                build = Some(start_build(scope, shared, roots.to_vec())?);
            }
            apply_dirty(shared)?;
            let changes = shared.changes.load(Ordering::Relaxed);
            if build.is_none() && changes != saved_changes && last_save.elapsed() >= SAVE_EVERY {
                save(shared, cache)?;
                last_save = Instant::now();
                saved_changes = changes;
            }
        }
        Ok::<_, String>(())
    })();
    if result.is_err() {
        shared.cancel.cancel();
    }
    let building = build.is_some();
    let joined = build.map_or(Ok(()), |build| join_build(build).map(|_| ()));
    match (result, joined) {
        (Err(error), Err(join_error)) if error != join_error => {
            return Err(format!("{error}\n{join_error}"));
        }
        (Err(error), _) | (_, Err(error)) => return Err(error),
        (Ok(()), Ok(())) => {}
    }
    if !building && shared.changes.load(Ordering::Relaxed) != saved_changes {
        save(shared, cache)?;
    }
    Ok(())
}

fn join_build(
    build: thread::ScopedJoinHandle<'_, lucis_rover_index::walk::BuildResult>,
) -> lucis_rover_index::walk::BuildResult {
    build.join().map_err(|payload| {
        format!(
            "File-name index rebuild panicked: {}",
            tasks::panic_message(payload)
        )
    })?
}

fn start_build<'scope>(
    scope: &'scope Scope<'scope, '_>,
    shared: &Arc<Shared>,
    roots: Vec<PathBuf>,
) -> Result<thread::ScopedJoinHandle<'scope, lucis_rover_index::walk::BuildResult>, String> {
    *shared
        .replay
        .lock()
        .map_err(|_| "The file-name index replay lock is poisoned.")? = Some(HashSet::new());
    let input = shared.clone();
    thread::Builder::new()
        .name("lucis-name-index-rebuild".into())
        .spawn_scoped(scope, move || {
            lucis_rover_index::walk::build(&roots, &input.progress, input.cancel.flag())
        })
        .map_err(|error| format!("Couldn't start the file-name index rebuild: {error}"))
}

fn save(shared: &Shared, cache: Option<&Path>) -> Result<(), String> {
    let Some(path) = cache else { return Ok(()) };
    let index = shared.read()?;
    let result = (|| {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        lucis_rover_index::cache::save(&index, path)
    })();
    if let Err(error) = result {
        shared.set_note(format!("Couldn't save the file-name index: {error}"))?;
    }
    Ok(())
}

fn fast_first_index(shared: &Shared, roots: &[PathBuf]) -> Result<bool, String> {
    let drives: Vec<char> = roots
        .iter()
        .filter_map(|root| {
            let text = root.to_string_lossy();
            let mut chars = text.chars();
            let drive = chars.next()?.to_ascii_uppercase();
            (drive.is_ascii_alphabetic() && chars.as_str() == ":\\").then_some(drive)
        })
        .collect();
    if drives.is_empty() || shared.stopped() {
        return Ok(false);
    }
    match crate::winhelper::index_volumes(&drives, shared.cancel.flag()) {
        Ok(volumes) => {
            if shared.stopped() {
                return Ok(false);
            }
            let mut index = Index::new();
            for (drive, records) in volumes {
                lucis_rover_index::ntfs::add_volume(&mut index, &format!("{drive}:"), records);
            }
            shared.progress.store(index.live(), Ordering::Relaxed);
            shared.swap(index)?;
            Ok(true)
        }
        Err(error) => {
            shared.set_note(format!("Fast indexing unavailable: {error}"))?;
            Ok(false)
        }
    }
}

fn watch(
    shared: &Arc<Shared>,
    roots: &[PathBuf],
) -> Result<Vec<notify::RecommendedWatcher>, String> {
    let mut watchers = Vec::new();
    for root in roots {
        let weak = Arc::downgrade(shared);
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Some(shared) = weak.upgrade().filter(|shared| !shared.stopped()) else {
                return;
            };
            handle_watch_event(&shared, event);
        });
        let watcher = watcher.and_then(|mut watcher| {
            watcher.watch(root, RecursiveMode::Recursive)?;
            Ok(watcher)
        });
        match watcher {
            Ok(watcher) => watchers.push(watcher),
            Err(error) => shared.set_note(format!(
                "Live file-name indexing is unavailable for {}: {error}",
                root.display()
            ))?,
        }
    }
    Ok(watchers)
}

pub(super) fn handle_watch_event(shared: &Shared, event: notify::Result<notify::Event>) {
    // Notify owns this thread; report callback failures through our supervised worker.
    let result = catch_unwind(AssertUnwindSafe(|| match event {
        Ok(event) => {
            if event.need_rescan() {
                shared.mark_overflow()?;
            }
            use notify::event::{AccessKind, AccessMode, MetadataKind, ModifyKind};
            if matches!(
                event.kind,
                notify::EventKind::Access(kind)
                    if kind != AccessKind::Close(AccessMode::Write)
            ) || matches!(
                event.kind,
                notify::EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime))
            ) {
                return Ok(());
            }
            event.paths.iter().try_for_each(|path| {
                if let Some(parent) = path.parent() {
                    shared.mark_dirty(parent.to_path_buf(), path.clone())?;
                }
                Ok::<_, String>(())
            })
        }
        Err(error) => {
            shared.mark_overflow()?;
            shared.set_note(format!("File-name index watch failed: {error}"))
        }
    }))
    .unwrap_or_else(|payload| {
        Err(format!(
            "File-name index watch callback panicked: {}",
            tasks::panic_message(payload)
        ))
    });
    if let Err(error) = result
        && let Err(status_error) = shared.fail(error.clone())
    {
        eprintln!("{error}\n{status_error}");
    }
}

pub(super) fn apply_dirty(shared: &Shared) -> Result<(), String> {
    let (mut pending, mut paths): (Vec<_>, _) = {
        let mut dirty = shared
            .dirty
            .lock()
            .map_err(|_| "The file-name index change lock is poisoned.")?;
        let paths = std::mem::take(
            &mut *shared
                .pending_paths
                .lock()
                .map_err(|_| "The file-name index pending-path lock is poisoned.")?,
        );
        (dirty.drain().collect(), paths)
    };
    if pending.is_empty() {
        if !paths.is_empty() {
            {
                let _index = shared.write()?;
                shared.publish_changes(paths)?;
            }
            shared.wake.request();
        }
        return Ok(());
    }
    for _ in 0..64 {
        if pending.is_empty() || shared.stopped() {
            break;
        }
        let mut retry = Vec::new();
        let mut reads = Vec::new();
        for directory in pending {
            if shared.stopped() {
                return Ok(());
            }
            let id = shared.read()?.lookup(&index_path(&directory));
            let Some(id) = id else {
                if let Some(parent) = directory.parent() {
                    retry.push(parent.to_path_buf());
                }
                continue;
            };
            reads.push((
                directory.clone(),
                id,
                lucis_rover_index::walk::read_entries(&directory),
            ));
        }
        let mut index = shared.write()?;
        shared.publish_changes(std::mem::take(&mut paths))?;
        for (directory, id, entries) in reads {
            match entries {
                Ok(entries) => {
                    let starts = index
                        .rescan_dir(id, &entries)
                        .into_iter()
                        .map(|child| (child, PathBuf::from(index.path(child) + "\\")))
                        .collect();
                    let issues = lucis_rover_index::walk::walk_into(
                        &mut index,
                        starts,
                        &AtomicUsize::new(0),
                        shared.cancel.flag(),
                    )?;
                    if let Some(note) = issues.and_then(|issues| issues.note()) {
                        shared.set_note(note)?;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if let Some(parent) = directory.parent() {
                        retry.push(parent.to_path_buf());
                    }
                }
                Err(error) => shared.set_note(format!(
                    "Couldn't refresh file names in {}: {error}",
                    directory.display()
                ))?,
            }
        }
        drop(index);
        retry.sort();
        retry.dedup();
        pending = retry;
    }
    shared
        .progress
        .store(shared.read()?.live(), Ordering::Relaxed);
    shared.wake.request();
    Ok(())
}
