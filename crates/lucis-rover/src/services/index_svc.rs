//! Owned name-index maintenance and shared searchable snapshots.

use super::tasks::{self, CancelToken, Task, Wake};
use lucis_rover_index::store::Index;
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

mod worker;

const MAX_DIRTY: usize = 10_000;
const MAX_NOTES: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Phase {
    Loading,
    Scanning,
    Refreshing,
    Ready,
    Failed(String),
}

pub(crate) struct Shared {
    index: RwLock<Index>,
    pub epoch: AtomicU64,
    pub changes: AtomicU64,
    pub progress: AtomicUsize,
    phase: Mutex<Phase>,
    note: Mutex<VecDeque<String>>,
    cancel: CancelToken,
    dirty: Mutex<HashSet<PathBuf>>,
    replay: Mutex<Option<HashSet<PathBuf>>>,
    overflow: AtomicBool,
    wake: Wake,
}

impl Shared {
    #[cfg(test)]
    pub(super) fn fixture(index: Index) -> Arc<Self> {
        let shared = Arc::new(Self::new(&Wake::new(|_| {})));
        shared.swap(index).unwrap();
        shared.set_phase(Phase::Ready).unwrap();
        shared
    }

    fn new(wake: &Wake) -> Self {
        Self {
            index: RwLock::new(Index::new()),
            epoch: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            progress: AtomicUsize::new(0),
            phase: Mutex::new(Phase::Loading),
            note: Mutex::new(VecDeque::new()),
            cancel: CancelToken::default(),
            dirty: Mutex::new(HashSet::new()),
            replay: Mutex::new(None),
            overflow: AtomicBool::new(false),
            wake: wake.clone(),
        }
    }

    pub fn read(&self) -> Result<std::sync::RwLockReadGuard<'_, Index>, String> {
        self.index
            .read()
            .map_err(|_| "The file-name index data lock is poisoned.".into())
    }

    pub fn try_read(&self) -> Result<Option<std::sync::RwLockReadGuard<'_, Index>>, String> {
        match self.index.try_read() {
            Ok(guard) => Ok(Some(guard)),
            Err(std::sync::TryLockError::WouldBlock) => Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                Err("The file-name index data lock is poisoned.".into())
            }
        }
    }

    fn write(&self) -> Result<std::sync::RwLockWriteGuard<'_, Index>, String> {
        self.index
            .write()
            .map_err(|_| "The file-name index data lock is poisoned.".into())
    }

    pub fn phase(&self) -> Phase {
        match self.phase.lock() {
            Ok(phase) => phase.clone(),
            Err(_) => Phase::Failed("The file-name index status lock is poisoned.".into()),
        }
    }

    pub fn note(&self) -> Option<String> {
        match self.note.lock() {
            Ok(notes) => (!notes.is_empty()).then(|| {
                notes
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            }),
            Err(_) => Some("The file-name index diagnostic lock is poisoned.".into()),
        }
    }

    fn set_phase(&self, phase: Phase) -> Result<(), String> {
        *self
            .phase
            .lock()
            .map_err(|_| "The file-name index status lock is poisoned.")? = phase;
        self.wake.request();
        Ok(())
    }

    fn set_note(&self, message: String) -> Result<(), String> {
        let mut notes = self
            .note
            .lock()
            .map_err(|_| "The file-name index diagnostic lock is poisoned.")?;
        if !notes.contains(&message) {
            if notes.len() == MAX_NOTES {
                notes.pop_front();
            }
            notes.push_back(message);
            drop(notes);
            self.wake.request();
        }
        Ok(())
    }

    fn fail(&self, message: String) -> Result<(), String> {
        let result = self
            .phase
            .lock()
            .map(|mut phase| *phase = Phase::Failed(message))
            .map_err(|_| "The file-name index status lock is poisoned.".into());
        self.cancel.cancel();
        result
    }

    fn swap(&self, fresh: Index) -> Result<(), String> {
        {
            let mut index = self.write()?;
            *index = fresh;
            self.epoch.fetch_add(1, Ordering::Relaxed);
        }
        self.wake.request();
        Ok(())
    }

    fn mark_dirty(&self, directory: PathBuf) -> Result<(), String> {
        if self.overflow.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut replay = self
            .replay
            .lock()
            .map_err(|_| "The file-name index replay lock is poisoned.")?;
        let mut dirty = self
            .dirty
            .lock()
            .map_err(|_| "The file-name index change lock is poisoned.")?;
        if dirty.len() >= MAX_DIRTY
            || replay
                .as_ref()
                .is_some_and(|replay| replay.len() >= MAX_DIRTY)
        {
            dirty.clear();
            if let Some(replay) = replay.as_mut() {
                replay.clear();
            }
            self.overflow.store(true, Ordering::Relaxed);
        } else {
            if let Some(replay) = replay.as_mut() {
                replay.insert(directory.clone());
            }
            dirty.insert(directory);
        }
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

struct Running {
    task: Task<Result<(), String>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
pub(crate) struct IndexService {
    shared: Option<Arc<Shared>>,
    running: Option<Running>,
    wanted: Option<bool>,
    attempted: bool,
}

impl IndexService {
    pub fn configure(&mut self, enabled: bool, admin: bool, wake: &Wake) -> Vec<String> {
        self.configure_using(enabled, admin, wake, worker::run)
    }

    fn configure_using(
        &mut self,
        enabled: bool,
        admin: bool,
        wake: &Wake,
        run: impl FnOnce(Arc<Shared>, bool) -> Result<(), String> + Send + 'static,
    ) -> Vec<String> {
        let wanted = enabled.then_some(admin);
        if self.wanted != wanted {
            self.shutdown();
            self.wanted = wanted;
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
                        Some("The file-name index worker stopped unexpectedly.".into())
                    }
                    _ => None,
                },
            };
            if let Some(error) = failure {
                if let Err(status_error) = running.shared.set_phase(Phase::Failed(error.clone())) {
                    notices.push(status_error);
                }
                notices.push(error);
            }
        }
        if self.running.is_none()
            && !self.attempted
            && let Some(admin) = self.wanted
        {
            self.attempted = true;
            let shared = Arc::new(Shared::new(wake));
            let input = shared.clone();
            match tasks::spawn("name-index", wake, shared.cancel.clone(), move || {
                run(input, admin)
            }) {
                Ok(task) => {
                    self.running = Some(Running {
                        task,
                        shared: shared.clone(),
                    });
                }
                Err(error) => {
                    let message = error.to_string();
                    if let Err(error) = shared.set_phase(Phase::Failed(message.clone())) {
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

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn shutdown(&mut self) {
        if let Some(running) = &self.running {
            running.task.cancel();
        }
        self.shared = None;
        self.wanted = None;
    }
}

/// A path as the current text-based index spells it.
pub(crate) fn index_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.trim_end_matches('\\').to_owned()
}

#[cfg(test)]
mod tests;
