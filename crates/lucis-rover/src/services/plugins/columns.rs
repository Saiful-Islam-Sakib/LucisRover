use super::{ColRef, read_prefix};
use crate::services::{
    listing_changes::{ListingRevisions, PaneListing},
    operation_changes::Changes,
    tasks::{self, CancelToken, Task, Wake},
};
use lucis_rover_core::entry::Entry;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, SystemTime},
};

const CACHE_MAX: usize = 50_000;
const CACHE_BYTES: usize = 64 * 1024 * 1024;
const QUEUE_MAX: usize = 2_000;
const BATCH_MAX: usize = 16;

type Key = (String, PathBuf);
type Ticket = Arc<AtomicBool>;
pub(crate) type Value = Result<Arc<str>, Arc<str>>;

struct Cached {
    modified: Option<SystemTime>,
    ticket: Ticket,
    value: Option<Value>,
    wanted: bool,
}

struct Job {
    key: Key,
    col: ColRef,
    name: String,
    ticket: Ticket,
}

impl Job {
    fn cancelled(&self, cancel: &CancelToken) -> bool {
        cancel.is_cancelled() || self.ticket.load(Ordering::Acquire)
    }

    fn read(&self, cancel: &CancelToken) -> Result<Option<String>, String> {
        if self.cancelled(cancel) {
            return Ok(None);
        }
        let column = self
            .col
            .column()
            .ok_or("The plugin column is unavailable.")?;
        let wasm = self
            .col
            .plugins
            .get(self.col.p)
            .and_then(|plugin| plugin.wasm.as_ref())
            .ok_or("The plugin module is unavailable.")?;
        let data = read_prefix(&self.key.1, column.bytes()).map_err(|error| error.to_string())?;
        if self.cancelled(cancel) {
            return Ok(None);
        }
        let value = wasm.column(&column.id, &self.name, &data)?;
        Ok((!self.cancelled(cancel)).then_some(value))
    }
}

struct Completed {
    key: Key,
    ticket: Ticket,
    value: Value,
}

struct Worker {
    task: Task<()>,
    results: Receiver<Completed>,
    expected: Vec<(Key, Ticket)>,
}

/// Window-owned column reads; invalidation never releases an executing worker's slot.
#[derive(Default)]
pub(crate) struct ColumnCache {
    cache: HashMap<Key, Cached>,
    queued: VecDeque<Job>,
    worker: Option<Worker>,
    bytes: usize,
    failure: Option<Arc<str>>,
    closing: bool,
    observed: ListingRevisions,
}

impl ColumnCache {
    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changes = self.observed.update(panes);
        self.invalidate_related(&changes);
    }

    pub(crate) fn invalidate_related(&mut self, changes: &Changes) {
        let keys: Vec<_> = self
            .cache
            .keys()
            .filter(|(_, path)| changes.affects(path))
            .cloned()
            .collect();
        for key in keys {
            self.forget(&key);
        }
        self.queued.retain(|job| {
            self.cache
                .get(&job.key)
                .is_some_and(|cached| Arc::ptr_eq(&cached.ticket, &job.ticket))
        });
        if changes.paths().next().is_some() {
            self.failure = None;
        }
        self.cancel_unwanted_worker();
    }

    pub(crate) fn clear(&mut self) {
        for cached in self.cache.values() {
            cached.ticket.store(true, Ordering::Release);
        }
        self.cache.clear();
        self.queued.clear();
        self.bytes = 0;
        self.failure = None;
        if let Some(worker) = &self.worker {
            worker.task.cancel();
        }
    }

    /// Marks a cell as visible; an error is distinct from a genuinely empty column value.
    pub(crate) fn value(&mut self, col: &ColRef, entry: &Entry) -> Option<Value> {
        let key = (col.key.clone(), entry.path.clone());
        if let Some(cached) = self.cache.get_mut(&key)
            && cached.modified == entry.modified
        {
            cached.wanted = true;
            return cached.value.clone();
        }
        self.forget(&key);
        if self.closing {
            return None;
        }
        if self.cache.len() >= CACHE_MAX {
            self.clear_ready();
        }
        let ticket = Arc::new(AtomicBool::new(false));
        self.cache.insert(
            key.clone(),
            Cached {
                modified: entry.modified,
                ticket: ticket.clone(),
                value: None,
                wanted: true,
            },
        );
        if let Some(error) = self.failure.clone() {
            self.store(&key, &ticket, Err(error));
        } else {
            self.queued.push_back(Job {
                key: key.clone(),
                col: col.clone(),
                name: entry.display_name.clone(),
                ticket,
            });
            if self.queued.len() > QUEUE_MAX {
                for _ in 0..QUEUE_MAX / 2 {
                    if let Some(old) = self.queued.pop_front()
                        && self.matches(&old.key, &old.ticket)
                    {
                        self.forget(&old.key);
                    }
                }
            }
        }
        self.cache.get(&key).and_then(|cached| cached.value.clone())
    }

    pub(crate) fn begin_frame(&mut self) -> Vec<String> {
        let outcome = self
            .worker
            .as_mut()
            .and_then(|worker| worker.task.try_outcome());
        let completed: Vec<_> = self
            .worker
            .as_ref()
            .map(|worker| worker.results.try_iter().collect())
            .unwrap_or_default();
        let mut failed = Vec::new();
        for completed in completed {
            if self.matches(&completed.key, &completed.ticket) {
                if let Err(error) = &completed.value {
                    failed.push(error.clone());
                }
                self.store(&completed.key, &completed.ticket, completed.value);
            } else if let Err(error) = completed.value {
                eprintln!("A retired plugin column read failed: {error}");
            }
        }
        let mut notices = Vec::new();
        if let Some(first) = failed.first() {
            notices.push(if failed.len() == 1 {
                first.to_string()
            } else {
                format!(
                    "{first}\n{} other plugin column read(s) failed.",
                    failed.len() - 1
                )
            });
        }
        if let Some(outcome) = outcome
            && let Some(worker) = self.worker.take()
        {
            let mut errors: Vec<_> = outcome
                .result
                .err()
                .into_iter()
                .chain(outcome.exit_error)
                .map(|error| error.to_string())
                .collect();
            if errors.is_empty()
                && worker.expected.iter().any(|(key, ticket)| {
                    self.matches(key, ticket)
                        && self
                            .cache
                            .get(key)
                            .is_some_and(|cached| cached.value.is_none())
                })
            {
                errors.push("The worker stopped without all column results.".into());
            }
            if !errors.is_empty() {
                let current = worker
                    .expected
                    .iter()
                    .any(|(key, ticket)| self.matches(key, ticket));
                let error: Arc<str> = format!(
                    "{}plugin column worker failed: {}\nRefresh to retry.",
                    if current { "The " } else { "A retired " },
                    errors.join("\n")
                )
                .into();
                notices.push(error.to_string());
                if current {
                    self.fail_pending(error);
                }
            }
        }
        for cached in self.cache.values_mut() {
            cached.wanted = false;
        }
        notices
    }

    pub(crate) fn end_frame(&mut self, wake: &Wake) -> Vec<String> {
        self.end_frame_using(wake, Job::read)
    }

    fn end_frame_using(
        &mut self,
        wake: &Wake,
        mut read: impl FnMut(&Job, &CancelToken) -> Result<Option<String>, String> + Send + 'static,
    ) -> Vec<String> {
        self.queued.retain(|job| {
            self.cache.get(&job.key).is_some_and(|cached| {
                cached.wanted && cached.value.is_none() && Arc::ptr_eq(&cached.ticket, &job.ticket)
            })
        });
        self.cache.retain(|_, cached| {
            if !cached.wanted && cached.value.is_none() {
                cached.ticket.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        self.cancel_unwanted_worker();
        if self.worker.is_some() {
            wake.request_after(Duration::from_millis(40));
            return Vec::new();
        }
        if self.closing || self.failure.is_some() {
            return Vec::new();
        }
        let mut jobs = Vec::new();
        while jobs.len() < BATCH_MAX {
            let Some(job) = self.queued.pop_back() else {
                break;
            };
            jobs.push(job);
        }
        if jobs.is_empty() {
            return Vec::new();
        }
        let expected = jobs
            .iter()
            .map(|job| (job.key.clone(), job.ticket.clone()))
            .collect();
        let (tx, results) = mpsc::sync_channel(BATCH_MAX);
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = tasks::spawn("plugin-columns", wake, cancel, move || {
            for job in jobs {
                if worker_cancel.is_cancelled() {
                    break;
                }
                if job.cancelled(&worker_cancel) {
                    continue;
                }
                let value = match read(&job, &worker_cancel) {
                    Ok(Some(value)) => Ok(Arc::from(value)),
                    Ok(None) => continue,
                    Err(error) => Err(format!(
                        "Plugin column {} couldn't read {}: {error}\nRefresh to retry.",
                        job.col.title,
                        job.key.1.display()
                    )
                    .into()),
                };
                if tx
                    .send(Completed {
                        key: job.key,
                        ticket: job.ticket,
                        value,
                    })
                    .is_err()
                {
                    eprintln!("A plugin column owner closed before receiving a read result.");
                    return;
                }
            }
        });
        match task {
            Ok(task) => {
                self.worker = Some(Worker {
                    task,
                    results,
                    expected,
                });
                Vec::new()
            }
            Err(error) => {
                let error: Arc<str> = format!("{error}\nRefresh to retry plugin columns.").into();
                self.fail_pending(error.clone());
                vec![error.to_string()]
            }
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn close(&mut self) {
        self.closing = true;
        self.queued.clear();
        self.cache.retain(|_, cached| {
            if cached.value.is_none() {
                cached.ticket.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        if let Some(worker) = &self.worker {
            worker.task.cancel();
        }
    }

    pub(crate) fn keep_running(&mut self) {
        self.closing = false;
    }

    fn cancel_unwanted_worker(&self) {
        if let Some(worker) = &self.worker
            && !worker.expected.iter().any(|(key, ticket)| {
                self.cache
                    .get(key)
                    .is_some_and(|cached| cached.wanted && Arc::ptr_eq(&cached.ticket, ticket))
            })
        {
            worker.task.cancel();
        }
    }

    fn matches(&self, key: &Key, ticket: &Ticket) -> bool {
        self.cache
            .get(key)
            .is_some_and(|cached| Arc::ptr_eq(&cached.ticket, ticket))
    }

    fn forget(&mut self, key: &Key) {
        if let Some(cached) = self.cache.remove(key) {
            cached.ticket.store(true, Ordering::Release);
            self.bytes -= cached.value.as_ref().map_or(0, value_bytes);
        }
    }

    fn clear_ready(&mut self) {
        self.cache.retain(|_, cached| {
            if cached.value.is_some() {
                cached.ticket.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        self.bytes = 0;
    }

    fn store(&mut self, key: &Key, ticket: &Ticket, mut value: Value) {
        if !self.matches(key, ticket) {
            return;
        }
        if value_bytes(&value) > CACHE_BYTES {
            value = Err("The plugin column value exceeds the cache budget.".into());
        }
        if self.bytes.saturating_add(value_bytes(&value)) > CACHE_BYTES {
            self.clear_ready();
        }
        if let Some(cached) = self.cache.get_mut(key) {
            self.bytes -= cached.value.as_ref().map_or(0, value_bytes);
            self.bytes += value_bytes(&value);
            cached.value = Some(value);
        }
    }

    fn fail_pending(&mut self, error: Arc<str>) {
        self.failure = Some(error.clone());
        self.queued.clear();
        let pending: Vec<_> = self
            .cache
            .iter()
            .filter(|(_, cached)| cached.value.is_none())
            .map(|(key, cached)| (key.clone(), cached.ticket.clone()))
            .collect();
        for (key, ticket) in pending {
            self.store(&key, &ticket, Err(error.clone()));
        }
    }
}

fn value_bytes(value: &Value) -> usize {
    match value {
        Ok(value) | Err(value) => value.len(),
    }
}

#[cfg(test)]
mod tests;
