use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};

use crate::services::tasks::{self, CancelToken, Task, TaskError, Wake};

use super::{Cloud, Conn, Status, access::MountPermit};

mod backend;
mod control;

const MAX_MOUNTS: usize = 26;

#[derive(Clone, Default)]
struct Control(Arc<AtomicBool>, Arc<AtomicU32>, Arc<AtomicBool>);

impl Control {
    fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// The user chose to stop a writable drive even if a program may still have a file open.
    fn accept_open_writers(&self) {
        self.2.store(true, Ordering::Release);
    }

    fn open_writers_accepted(&self) -> bool {
        self.2.load(Ordering::Acquire)
    }

    fn take_stop(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }

    fn process_started(&self, id: u32) {
        self.1.store(id, Ordering::Release);
    }

    fn process_id(&self) -> u32 {
        self.1.load(Ordering::Acquire)
    }
}

type Completion = Result<(), String>;

struct Pending {
    task: Task<Completion>,
    updates: Receiver<Status>,
    control: Control,
    stopping: bool,
    _permit: MountPermit,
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
        pending.control.stop();
        pending.task.cancel();
        pending.stopping = true;
        self.status.insert(id.to_owned(), Status::Disconnecting);
        Ok(())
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

    pub fn begin_shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.block_new();
        for (id, pending) in &mut self.pending {
            pending.control.stop();
            pending.task.cancel();
            pending.stopping = true;
            self.status.insert(id.clone(), Status::Disconnecting);
        }
    }

    pub fn keep_running(&mut self) {
        self.closing = false;
        self.shutting_down = false;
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
                Ok(Ok(())) => {
                    self.status.insert(id.clone(), Status::Off);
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
