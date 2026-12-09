//! Owned native STA dispatch; accepted verbs are never automatically replayed.

use super::{
    tasks::{self, CancelToken, Task},
    wake::Wake,
};
use crate::platform::shellmenu::{self as native, Event, Signal, Work};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, Sender},
};

pub(crate) use native::{Reply, Request, Target, set_dark};

struct Worker {
    task: Task<Result<(), String>>,
    tx: Sender<Work>,
    events: Receiver<Event>,
    signal: Signal,
    stopping: bool,
    waiting: Option<Result<native::Waiting, String>>,
}

struct Pending {
    label: String,
    started: bool,
}

#[derive(Default)]
pub(crate) struct Update {
    pub replies: Vec<Reply>,
    pub notices: Vec<String>,
    pub failed: bool,
}

pub(crate) struct ShellHost {
    wake: Wake,
    worker: Option<Worker>,
    pending: BTreeMap<u64, Pending>,
    next_id: u64,
    nudges: Vec<Task<Result<(), String>>>,
    closing: bool,
    restart_when_stopped: bool,
    notices: Vec<String>,
}

impl ShellHost {
    pub(crate) fn start(wake: &Wake) -> Self {
        let mut host = Self::empty(wake);
        if let Err(error) = host.start_worker(native::run) {
            host.notices.push(error);
        }
        host
    }

    fn empty(wake: &Wake) -> Self {
        Self {
            wake: wake.clone(),
            worker: None,
            pending: BTreeMap::new(),
            next_id: 0,
            nudges: Vec::new(),
            closing: false,
            restart_when_stopped: false,
            notices: Vec::new(),
        }
    }

    fn start_worker(
        &mut self,
        run: impl FnOnce(Receiver<Work>, Sender<Event>, Wake, Signal, CancelToken) -> Result<(), String>
        + Send
        + 'static,
    ) -> Result<(), String> {
        let signal = Signal::new()?;
        let worker_signal = signal.clone();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let wake = self.wake.clone();
        let (tx, rx) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let task = tasks::spawn("native-shell", &self.wake, cancel, move || {
            run(rx, events_tx, wake, worker_signal, worker_cancel)
        })
        .map_err(|error| error.to_string())?;
        self.worker = Some(Worker {
            task,
            tx,
            events,
            signal,
            stopping: false,
            waiting: None,
        });
        Ok(())
    }

    pub(crate) fn send(&mut self, request: Request) -> Result<(), String> {
        if self.closing {
            return Err(
                "Closing is waiting for Windows shell requests. Choose Keep running before opening another native menu or Properties window."
                    .into(),
            );
        }
        if self.worker.is_none() {
            self.start_worker(native::run)?;
        }
        let worker = self
            .worker
            .as_ref()
            .ok_or("The native shell is unavailable.")?;
        if worker.stopping {
            return Err("The native shell is still stopping. Try again after it finishes.".into());
        }
        let id = self
            .next_id
            .checked_add(1)
            .ok_or("Native shell request identifiers are exhausted.")?;
        self.next_id = id;
        self.pending.insert(
            id,
            Pending {
                label: label(&request),
                started: false,
            },
        );
        if worker.tx.send(Work::Request(id, request)).is_err() {
            self.pending.remove(&id);
            return Err("The native shell stopped before accepting the request. Try again after its failure is reported.".into());
        }
        worker.signal.notify().map_err(|error| {
            format!("The native shell request was queued, but its wake signal failed: {error}. It may still run; don't submit it again until its outcome is known.")
        })
    }

    pub(crate) fn is_busy(&self) -> bool {
        !self.pending.is_empty() || !self.nudges.is_empty() || self.waiting().is_some()
    }

    pub(crate) fn waiting(&self) -> Option<&Result<native::Waiting, String>> {
        self.worker
            .as_ref()
            .and_then(|worker| worker.waiting.as_ref())
    }

    pub(crate) fn is_running(&self) -> bool {
        self.worker.is_some() || !self.nudges.is_empty()
    }

    pub(crate) fn block_new(&mut self) {
        self.closing = true;
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), String> {
        self.block_new();
        self.restart_when_stopped = false;
        for nudge in &self.nudges {
            nudge.cancel();
        }
        if let Some(worker) = &mut self.worker
            && !worker.stopping
        {
            worker.stopping = true;
            worker
                .tx
                .send(Work::Stop)
                .map_err(|_| "The native shell stopped unexpectedly while closing.".to_owned())?;
            worker.signal.notify()?;
        }
        Ok(())
    }

    pub(crate) fn keep_running(&mut self) {
        self.closing = false;
        self.restart_when_stopped = self.worker.as_ref().is_some_and(|worker| worker.stopping);
    }

    pub(crate) fn poll(&mut self) -> Update {
        let mut update = Update {
            notices: std::mem::take(&mut self.notices),
            ..Default::default()
        };
        let outcome = self
            .worker
            .as_mut()
            .and_then(|worker| worker.task.try_outcome());
        let events: Vec<_> = self
            .worker
            .iter()
            .flat_map(|worker| worker.events.try_iter())
            .collect();
        for event in events {
            match event {
                Event::Started(id) => {
                    if let Some(pending) = self.pending.get_mut(&id) {
                        pending.started = true;
                    } else {
                        update.failed = true;
                        update
                            .notices
                            .push(format!("The native shell started an unknown request {id}."));
                    }
                }
                Event::Returned(id, result) => {
                    if let Some(pending) = self.pending.remove(&id) {
                        if let Err(error) = result {
                            update.failed = true;
                            update.notices.push(format!("{}: {error}", pending.label));
                        }
                    } else {
                        update.failed = true;
                        update.notices.push(format!(
                            "The native shell returned an unknown request {id}."
                        ));
                    }
                }
                Event::Reply(reply) => update.replies.push(reply),
                Event::NudgePointer(window) => self.start_nudge(window, &mut update),
                Event::Waiting(waiting) => {
                    if let Err(error) = &waiting {
                        update.failed = true;
                        update.notices.push(error.clone());
                    }
                    if let Some(worker) = &mut self.worker {
                        worker.waiting = Some(waiting);
                    }
                }
            }
        }
        if let Some(outcome) = outcome {
            let result = outcome
                .result
                .unwrap_or_else(|error| Err(error.to_string()));
            if result.is_ok() && self.worker.as_ref().is_some_and(|worker| !worker.stopping) {
                update.failed = true;
                update.notices.push(
                    "The native shell worker stopped unexpectedly; accepted commands are not retried automatically."
                        .into(),
                );
            }
            if let Err(error) = result {
                update.failed = true;
                update.notices.push(error);
            }
            if let Some(error) = outcome.exit_error {
                update.failed = true;
                update.notices.push(error.to_string());
            }
            for (_, pending) in std::mem::take(&mut self.pending) {
                update.failed = true;
                update.notices.push(if pending.started {
                    format!(
                        "{} stopped without a confirmed outcome. Its command may already have run; check before retrying.",
                        pending.label
                    )
                } else {
                    format!("{} was not started.", pending.label)
                });
            }
            self.worker = None;
            if self.restart_when_stopped && !self.closing {
                self.restart_when_stopped = false;
                if let Err(error) = self.start_worker(native::run) {
                    update.failed = true;
                    update.notices.push(error);
                }
            }
        }
        for index in (0..self.nudges.len()).rev() {
            let Some(outcome) = self.nudges[index].try_outcome() else {
                continue;
            };
            self.nudges.remove(index);
            if let Err(error) = outcome
                .result
                .unwrap_or_else(|error| Err(error.to_string()))
            {
                update.failed = true;
                update.notices.push(error);
            }
            if let Some(error) = outcome.exit_error {
                update.failed = true;
                update.notices.push(error.to_string());
            }
        }
        update
    }

    fn start_nudge(&mut self, window: isize, update: &mut Update) {
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        match tasks::spawn("shell-pointer-refresh", &self.wake, cancel, move || {
            native::nudge_pointer(window, &worker_cancel)
        }) {
            Ok(task) => self.nudges.push(task),
            Err(error) => {
                update.failed = true;
                update.notices.push(error.to_string());
            }
        }
    }
}

impl Drop for ShellHost {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.task.cancel();
            if let Err(error) = worker.signal.notify() {
                eprintln!("{error}");
            }
        }
    }
}

fn label(request: &Request) -> String {
    let (kind, target) = match request {
        Request::Menu { target, .. } => ("Windows menu", target),
        Request::Verb { target, verb } => (*verb, target),
        #[cfg(test)]
        Request::Probe(_) => return "Native callback probe".into(),
    };
    match target {
        Target::Items(paths) => match paths.as_slice() {
            [path] => format!("{kind} for {}", path.display()),
            _ => format!("{kind} for {} items", paths.len()),
        },
        Target::Background(path) => format!("{kind} for {}", path.display()),
    }
}

#[cfg(test)]
mod tests;
