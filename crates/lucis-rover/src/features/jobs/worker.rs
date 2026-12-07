use super::state::JobEvent;
use crate::services::{
    tasks::{self, Task, TaskError},
    wake::Wake,
};
use lucis_rover_core::error::FsErrorKind;
use lucis_rover_ops::{
    exec::{Conflict, Control, ErrorChoice, Observer, Progress, Report, Resolution, StepError},
    plan::Plan,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    time::Duration,
};

pub(super) const MAX_UPDATES: usize = 256;
const ANSWER_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Planning,
    Execution,
    Archive,
    NewFolder,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Planning => "transfer-plan",
            Self::Execution => "file-operation",
            Self::Archive => "archive-operation",
            Self::NewFolder => "new-folder-name",
        }
    }

    pub(super) fn mutates(self) -> bool {
        matches!(self, Self::Execution | Self::Archive)
    }
}

pub(super) enum Outcome {
    Planned(Box<Plan>, Vec<String>),
    NewFolderReady(PathBuf),
    Cancelled,
    Finished(Box<Report>),
}

enum Message {
    Update(JobEvent),
    Finished(Outcome),
}

pub(super) struct Completion {
    pub(super) outcome: Option<Outcome>,
    pub(super) error: Option<TaskError>,
}

pub(super) struct Worker {
    pub(super) kind: Kind,
    task: Task<()>,
    messages: Receiver<Message>,
    outcome: Option<Outcome>,
    finished: Option<Result<(), TaskError>>,
}

impl Worker {
    pub(super) fn spawn(
        kind: Kind,
        control: Arc<Control>,
        wake: &Wake,
        work: impl FnOnce(&mut ChannelObserver) -> Outcome + Send + 'static,
    ) -> Result<Self, TaskError> {
        let (tx, messages) = mpsc::sync_channel(MAX_UPDATES);
        let worker_wake = wake.clone();
        let task = tasks::spawn(kind.name(), wake, control.cancel_token(), move || {
            let mut observer = ChannelObserver {
                tx,
                control,
                wake: worker_wake,
                failure: None,
            };
            let outcome = work(&mut observer);
            observer.finish(outcome);
        })?;
        Ok(Self {
            kind,
            task,
            messages,
            outcome: None,
            finished: None,
        })
    }

    pub(super) fn poll(&mut self) -> Vec<JobEvent> {
        if self.finished.is_none() {
            self.finished = self.task.try_take();
        }
        let mut updates = Vec::new();
        for _ in 0..MAX_UPDATES {
            match self.messages.try_recv() {
                Ok(Message::Update(event)) => updates.push(event),
                Ok(Message::Finished(outcome)) => self.outcome = Some(outcome),
                Err(_) => break,
            }
        }
        updates
    }

    pub(super) fn take_finished(&mut self) -> Option<Completion> {
        let terminal = self.finished.take()?;
        let outcome = self.outcome.take();
        let error = terminal.err().or_else(|| {
            outcome.is_none().then(|| TaskError::Incomplete {
                name: self.kind.name().into(),
            })
        });
        Some(Completion { outcome, error })
    }
}

pub(super) fn failure(path: PathBuf, reason: String) -> StepError {
    StepError {
        action: "complete the background operation",
        path,
        kind: FsErrorKind::Other,
        detail: reason.clone(),
        reason,
        holders: Vec::new(),
    }
}

pub(super) struct ChannelObserver {
    tx: SyncSender<Message>,
    control: Arc<Control>,
    wake: Wake,
    failure: Option<StepError>,
}

impl ChannelObserver {
    fn fail(&mut self, path: &Path, reason: &str) {
        if self.failure.is_none() {
            self.failure = Some(failure(path.to_path_buf(), reason.into()));
        }
        self.control.cancel();
    }

    fn send(&mut self, event: JobEvent, path: &Path) -> bool {
        let mut message = Message::Update(event);
        loop {
            if self.control.is_cancelled() {
                return false;
            }
            match self.tx.try_send(message) {
                Ok(()) => {
                    self.wake.request();
                    return true;
                }
                Err(TrySendError::Full(pending)) => {
                    message = pending;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.fail(
                        path,
                        "The operation's update channel closed before completion.",
                    );
                    return false;
                }
            }
        }
    }

    fn answer<T>(&mut self, receiver: Receiver<T>, path: &Path) -> Option<T> {
        loop {
            if self.control.is_cancelled() {
                return None;
            }
            match receiver.recv_timeout(ANSWER_POLL) {
                Ok(answer) => return (!self.control.is_cancelled()).then_some(answer),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.fail(path, "The operation question closed without an answer.");
                    return None;
                }
            }
        }
    }

    fn finish(mut self, mut outcome: Outcome) {
        if let Some(error) = self.failure.take() {
            outcome = match outcome {
                Outcome::Finished(mut report) => {
                    report.errors.push(error);
                    Outcome::Finished(report)
                }
                _ => Outcome::Finished(Box::new(Report {
                    errors: vec![error],
                    ..Report::default()
                })),
            };
        }
        if let Outcome::Finished(report) = &mut outcome {
            report.cancelled |= self.control.is_cancelled();
        }
        // The task's final wake may panic after this send. Keep the report in its own FIFO.
        if self.tx.send(Message::Finished(outcome)).is_err() {
            eprintln!("An operation owner closed before receiving its terminal outcome.");
        }
    }
}

impl Observer for ChannelObserver {
    fn progress(&mut self, progress: &Progress) {
        self.send(JobEvent::Progress(progress.clone()), &progress.current);
    }

    fn conflict(&mut self, conflict: &Conflict) -> (Resolution, bool) {
        let (reply, answer) = mpsc::channel();
        if !self.send(
            JobEvent::Conflict(Box::new(conflict.clone()), reply),
            &conflict.dst,
        ) {
            return (Resolution::Skip, false);
        }
        self.answer(answer, &conflict.dst)
            .unwrap_or((Resolution::Skip, false))
    }

    fn error(&mut self, error: &StepError) -> ErrorChoice {
        let (reply, answer) = mpsc::channel();
        if !self.send(JobEvent::Error(Box::new(error.clone()), reply), &error.path) {
            return ErrorChoice::Cancel;
        }
        self.answer(answer, &error.path)
            .unwrap_or(ErrorChoice::Cancel)
    }
}
