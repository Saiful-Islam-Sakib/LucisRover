use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

use crate::services::tasks::{self, CancelToken, Task, TaskError, Wake};

use super::{Cloud, Conn, Status, access::MountPermit};

mod backend;
mod control;

const MAX_MOUNTS: usize = 26;

/// Whether a drive of this connection was left running by an earlier run.
pub(crate) fn left_running(id: &str) -> bool {
    backend::left_running(id)
}
/// How long a disconnect may wait before Force disconnect is offered.
const FORCE_AFTER: Duration = Duration::from_secs(15);

/// For the uninstaller: stops drives earlier runs left running. Waits up to `wait` for uploads,
/// then ends them; files that hadn't uploaded stay in the cache. Returns what went wrong.
pub(crate) fn stop_left_running(conns: &[Conn], wait: Duration) -> Vec<String> {
    let mut problems = Vec::new();
    for conn in conns.iter().filter(|conn| left_running(&conn.id)) {
        let control = Control::default();
        control.accept_open_writers();
        control.stop();
        let (sender, updates) = mpsc::sync_channel(8);
        let (worker, owned) = (control.clone(), conn.clone());
        let task = tasks::spawn(
            "cloud-mount",
            &Wake::new(|_| {}),
            CancelToken::default(),
            move || backend::stop_survivor(&owned, &worker, &sender),
        );
        let mut task = match task {
            Ok(task) => task,
            Err(error) => {
                problems.push(format!("{}: {error}", conn.name));
                continue;
            }
        };
        let started = Instant::now();
        let mut forced = false;
        let outcome = loop {
            updates.try_iter().for_each(drop);
            if let Some(outcome) = task.try_take() {
                break Some(outcome);
            }
            if !forced && started.elapsed() >= wait {
                forced = true;
                control.force();
            }
            if started.elapsed() >= wait + Duration::from_secs(30) {
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        match outcome {
            Some(Ok(Ok(_))) => {}
            Some(Ok(Err(error))) => problems.push(format!("{}: {error}", conn.name)),
            Some(Err(error)) => problems.push(format!("{}: {error}", conn.name)),
            None => problems.push(format!("{}: the drive didn't stop in time.", conn.name)),
        }
    }
    problems
}

#[derive(Clone, Default)]
struct Control {
    stop: Arc<AtomicBool>,
    process: Arc<AtomicU32>,
    open_writers: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
    force: Arc<AtomicBool>,
}

impl Control {
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// The user chose to stop a writable drive even if a program may still have a file open.
    fn accept_open_writers(&self) {
        self.open_writers.store(true, Ordering::Release);
    }

    fn open_writers_accepted(&self) -> bool {
        self.open_writers.load(Ordering::Acquire)
    }

    fn take_stop(&self) -> bool {
        self.stop.swap(false, Ordering::AcqRel)
    }

    /// The app is closing and the drive should keep running without it.
    fn release(&self) {
        self.release.store(true, Ordering::Release);
    }

    fn take_release(&self) -> bool {
        self.release.swap(false, Ordering::AcqRel)
    }

    /// End the process now, even with uploads waiting; they stay in the cache.
    fn force(&self) {
        self.force.store(true, Ordering::Release);
    }

    fn take_force(&self) -> bool {
        self.force.swap(false, Ordering::AcqRel)
    }

    fn process_started(&self, id: u32) {
        self.process.store(id, Ordering::Release);
    }

    fn process_id(&self) -> u32 {
        self.process.load(Ordering::Acquire)
    }
}

/// How a drive's worker ended without an error.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Stopped,
    /// Left running for the next launch to take back.
    Released,
    /// Ended without waiting for uploads.
    Forced,
}

type Completion = Result<Ended, String>;

struct Pending {
    task: Task<Completion>,
    updates: Receiver<Status>,
    control: Control,
    stopping: bool,
    stopping_since: Option<Instant>,
    _permit: MountPermit,
}

impl Pending {
    fn begin_stop(&mut self) {
        self.control.stop();
        self.task.cancel();
        self.stopping = true;
        self.stopping_since.get_or_insert_with(Instant::now);
    }
}

impl Pending {
    fn drain(&mut self, id: &str, status: &mut HashMap<String, Status>, update: &mut Update) {
        for next in self.updates.try_iter() {
            if self.stopping && matches!(next, Status::On(_) | Status::Connecting) {
                continue;
            }
            if let Status::Error(error) = &next {
                update.failed = true;
                update.notices.push(error.clone());
            }
            status.insert(id.to_owned(), next);
        }
    }
}

pub(crate) struct Mounts {
    pending: HashMap<String, Pending>,
    status: HashMap<String, Status>,
    wake: Wake,
    closing: bool,
    shutting_down: bool,
    /// Drives left running at close, to take back if closing is cancelled.
    released: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Update {
    pub notices: Vec<String>,
    pub failed: bool,
}

impl Mounts {
    pub fn new(wake: &Wake) -> Self {
        Self {
            pending: HashMap::new(),
            status: HashMap::new(),
            wake: wake.clone(),
            closing: false,
            shutting_down: false,
            released: Vec::new(),
        }
    }

    pub fn status(&self, id: &str) -> Status {
        self.status.get(id).cloned().unwrap_or(Status::Off)
    }

    pub fn is_busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn retained(&self, id: &str) -> bool {
        self.pending.contains_key(id)
    }

    pub fn ensure_programs_can_close(&self, pids: &[u32]) -> Result<(), String> {
        if pids.is_empty() {
            return Ok(());
        }
        for pending in self.pending.values() {
            let pid = pending.control.process_id();
            if pid == 0 {
                return Err("Cloud preparation has not reported its original process yet. Wait before closing Windows programs.".into());
            }
            if pids.contains(&pid) {
                return Err("This is an owned cloud backend. Use its Disconnect control; Windows program-close must not bypass safe disconnect or force termination.".into());
            }
        }
        Ok(())
    }

    pub fn connect(
        &mut self,
        service: &Cloud,
        conn: Conn,
        startup: Option<Arc<AtomicBool>>,
    ) -> Result<(), String> {
        let id = conn.id.clone();
        self.connect_using(
            service,
            &id,
            startup,
            move |permit, control, updates, wake| {
                let cancel = CancelToken::default();
                let worker_cancel = cancel.clone();
                tasks::spawn("cloud-mount", wake, cancel, move || {
                    backend::run(conn, permit, control, updates, worker_cancel)
                })
            },
        )
    }

    fn connect_using(
        &mut self,
        service: &Cloud,
        id: &str,
        startup: Option<Arc<AtomicBool>>,
        spawn: impl FnOnce(
            MountPermit,
            Control,
            SyncSender<Status>,
            &Wake,
        ) -> Result<Task<Completion>, TaskError>,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before connecting another cloud drive.".into());
        }
        if self.pending.contains_key(id) {
            return Err("Wait for this cloud connection's actual exit before reconnecting.".into());
        }
        if self.pending.len() >= MAX_MOUNTS {
            return Err("The cloud connection limit is reached. Disconnect a drive first.".into());
        }
        let permit = service.acquire_mount(id, startup)?;
        let retained = permit.clone();
        let control = Control::default();
        let (sender, updates) = mpsc::sync_channel(8);
        let task = match spawn(permit, control.clone(), sender, &self.wake) {
            Ok(task) => task,
            Err(error) => {
                let error = error.to_string();
                self.status
                    .insert(id.to_owned(), Status::Error(error.clone()));
                return Err(error);
            }
        };
        self.pending.insert(
            id.to_owned(),
            Pending {
                task,
                updates,
                control,
                stopping: false,
                stopping_since: None,
                _permit: retained,
            },
        );
        self.status.insert(id.to_owned(), Status::Connecting);
        Ok(())
    }

    pub fn disconnect(&mut self, id: &str) -> Result<(), String> {
        let Some(pending) = self.pending.get_mut(id) else {
            return Err("This connection has no retained cloud process or preparation.".into());
        };
        pending.begin_stop();
        self.status.insert(id.to_owned(), Status::Disconnecting);
        Ok(())
    }

    /// Ends a drive now without waiting for uploads; they stay in the cache and upload the next
    /// time it connects.
    pub fn force_disconnect(&mut self, id: &str) -> Result<(), String> {
        let Some(pending) = self.pending.get_mut(id) else {
            return Err("This connection has no retained cloud process or preparation.".into());
        };
        pending.begin_stop();
        pending.control.force();
        Ok(())
    }

    /// Whether a disconnect has waited long enough that Force disconnect is offered. Not at once
    /// on a refusal: Disconnect anyway, which still finishes uploads, comes first.
    pub fn can_force(&self, id: &str) -> bool {
        self.pending.get(id).is_some_and(|pending| {
            pending.control.process_id() != 0
                && pending
                    .stopping_since
                    .is_some_and(|since| since.elapsed() >= FORCE_AFTER)
        })
    }

    pub fn can_force_any(&self) -> bool {
        self.pending.keys().any(|id| self.can_force(id))
    }

    pub fn force_all(&mut self) {
        let ids: Vec<_> = self.pending.keys().cloned().collect();
        for id in ids {
            if self.can_force(&id) {
                let _ = self.force_disconnect(&id);
            }
        }
    }

    /// Whether closing has to wait on a drive: always when drives disconnect on close, and
    /// otherwise only for one the user is disconnecting or that couldn't be kept running.
    pub fn blocks_close(&self, keep: bool) -> bool {
        self.pending.iter().any(|(id, pending)| {
            !keep || pending.stopping || matches!(self.status.get(id), Some(Status::Error(_)))
        })
    }

    /// Disconnects even if a program may still have a file open for writing; uploads still
    /// finish first, and a cache with errors still keeps the drive.
    pub fn disconnect_anyway(&mut self, id: &str) -> Result<(), String> {
        let Some(pending) = self.pending.get(id) else {
            return Err("This connection has no retained cloud process or preparation.".into());
        };
        pending.control.accept_open_writers();
        self.disconnect(id)
    }

    /// Whether a drive is still held because its disconnect couldn't be confirmed.
    pub fn disconnect_refused(&self) -> bool {
        self.pending
            .keys()
            .any(|id| matches!(self.status.get(id), Some(Status::Error(_))))
    }

    /// Why a held drive couldn't disconnect, for the close screen.
    pub fn disconnect_problem(&self) -> Option<&str> {
        self.pending
            .keys()
            .find_map(|id| match self.status.get(id) {
                Some(Status::Error(error)) => Some(error.as_str()),
                _ => None,
            })
    }

    /// "Disconnect anyway" for every drive, from the close screen.
    pub fn disconnect_all_anyway(&mut self) {
        let ids: Vec<_> = self.pending.keys().cloned().collect();
        for id in ids {
            let _ = self.disconnect_anyway(&id);
        }
    }

    pub fn block_new(&mut self) {
        self.closing = true;
    }

    /// Stops every drive for closing, or with `keep` leaves running drives for the next launch.
    pub fn begin_shutdown(&mut self, keep: bool) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.block_new();
        for (id, pending) in &mut self.pending {
            if keep && !pending.stopping && pending.control.process_id() != 0 {
                pending.control.release();
            } else {
                pending.begin_stop();
                self.status.insert(id.clone(), Status::Disconnecting);
            }
        }
    }

    /// Closing was cancelled. Returns drives that were left running, to take back.
    pub fn keep_running(&mut self) -> Vec<String> {
        self.closing = false;
        self.shutting_down = false;
        for pending in self.pending.values() {
            // A release the worker hasn't acted on yet is withdrawn.
            pending.control.take_release();
        }
        std::mem::take(&mut self.released)
    }

    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let mut finished = Vec::new();
        for (id, pending) in &mut self.pending {
            pending.drain(id, &mut self.status, &mut update);
            let Some(outcome) = pending.task.try_outcome() else {
                continue;
            };
            pending.drain(id, &mut self.status, &mut update);
            match outcome.result {
                Ok(Ok(Ended::Stopped)) => {
                    self.status.insert(id.clone(), Status::Off);
                }
                Ok(Ok(Ended::Released)) => {
                    self.status.insert(id.clone(), Status::Off);
                    self.released.push(id.clone());
                }
                Ok(Ok(Ended::Forced)) => {
                    self.status.insert(id.clone(), Status::Off);
                    update.notices.push("Cloud drive force-disconnected. Files that hadn't uploaded stay in the cache and upload the next time it connects.".into());
                }
                Ok(Err(error)) => {
                    self.status.insert(id.clone(), Status::Error(error.clone()));
                    update.failed = true;
                    update.notices.push(error);
                }
                Err(error) => {
                    let error = format!(
                        "{error}. Cloud completion and pending uploads are unconfirmed; cached data was not removed. Inspect it before changing this connection."
                    );
                    self.status.insert(id.clone(), Status::Error(error.clone()));
                    update.failed = true;
                    update.notices.push(error);
                }
            }
            if let Some(error) = outcome.exit_error {
                update.failed = true;
                update.notices.push(error.to_string());
            }
            finished.push(id.clone());
        }
        for id in finished {
            self.pending.remove(&id);
        }
        if self.is_busy() {
            let changing = self.status.values().any(|status| {
                matches!(
                    status,
                    Status::Connecting | Status::Disconnecting | Status::Draining { .. }
                )
            });
            self.wake.request_after(if changing {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(1)
            });
        }
        update
    }
}

#[cfg(test)]
mod tests;
