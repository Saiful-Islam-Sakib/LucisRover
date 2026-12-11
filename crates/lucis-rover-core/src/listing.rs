use std::{
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

use crate::{
    entry::Entry,
    error::FsError,
    provider::{FilesystemProvider, Location, LocationProvider, ProviderEntry},
    tasks::{self, CancelToken, Task, TaskError, Wake},
};

pub type RequestId = u64;

// Keep the 100k-file reference workload pipelined while bounding stalled consumers.
const QUEUED_BATCHES: usize = 16;

#[derive(Debug)]
pub enum ListEvent {
    Batch {
        id: RequestId,
        entries: Vec<Entry>,
    },
    /// `skipped` counts entries whose metadata couldn't be read.
    Done {
        id: RequestId,
        skipped: usize,
        elapsed: Duration,
    },
    Failed {
        id: RequestId,
        error: FsError,
    },
}

impl ListEvent {
    pub fn id(&self) -> RequestId {
        match self {
            Self::Batch { id, .. } | Self::Done { id, .. } | Self::Failed { id, .. } => *id,
        }
    }
}

/// Lists directories on background threads and streams results in batches.
///
/// Only the current request can deliver results. Retired workers cancel cooperatively.
pub struct Lister {
    current: Option<Request>,
    wake: Wake,
}

struct Request {
    task: Task<Result<Listed, FsError>>,
    batches: Receiver<Vec<Entry>>,
    path: PathBuf,
    finished: Option<Result<Listed, FsError>>,
}

struct Listed {
    skipped: usize,
    elapsed: Duration,
}

impl Lister {
    /// `wake` is called whenever events are available (e.g. to request a UI repaint).
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            current: None,
            wake: Wake::new(move |_| wake()),
        }
    }

    pub fn request(&mut self, path: PathBuf) -> Result<RequestId, TaskError> {
        let root = path.clone();
        self.start(path, move |tx, cancel, wake| {
            list(root, &tx, &cancel, &wake)
        })
    }

    fn start(
        &mut self,
        path: PathBuf,
        work: impl FnOnce(SyncSender<Vec<Entry>>, CancelToken, Wake) -> Result<Listed, FsError>
        + Send
        + 'static,
    ) -> Result<RequestId, TaskError> {
        self.cancel();
        let (tx, batches) = mpsc::sync_channel(QUEUED_BATCHES);
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let wake = self.wake.clone();
        let task = tasks::spawn("directory-listing", &self.wake, cancel, move || {
            work(tx, worker_cancel, wake)
        })?;
        let id = task.generation();
        self.current = Some(Request {
            task,
            batches,
            path,
            finished: None,
        });
        Ok(id)
    }

    /// Cancels whatever is in flight without starting anything new.
    pub fn cancel(&mut self) {
        self.current = None;
    }

    /// Streams batches, then reports completion only after all batches and actual worker exit.
    pub fn try_recv(&mut self) -> Option<ListEvent> {
        let current = self.current.as_mut()?;
        let id = current.task.generation();
        if current.finished.is_none() {
            current.finished = current.task.try_take().map(|result| {
                result.unwrap_or_else(|error| {
                    Err(FsError::from_io(&current.path, &io::Error::other(error)))
                })
            });
        }
        if let Ok(entries) = current.batches.try_recv() {
            return Some(ListEvent::Batch { id, entries });
        }
        let result = current.finished.take()?;
        self.current = None;
        Some(match result {
            Ok(Listed { skipped, elapsed }) => ListEvent::Done {
                id,
                skipped,
                elapsed,
            },
            Err(error) => ListEvent::Failed { id, error },
        })
    }
}

fn list(
    path: PathBuf,
    tx: &SyncSender<Vec<Entry>>,
    cancel: &CancelToken,
    wake: &Wake,
) -> Result<Listed, FsError> {
    let start = Instant::now();
    let cancelled = || {
        FsError::from_io(
            &path,
            &io::Error::new(
                io::ErrorKind::Interrupted,
                "The directory listing was cancelled or its receiver closed.",
            ),
        )
    };
    let check = || {
        if cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    };
    let send = |batch| {
        check()?;
        // Retiring a request drops its sole receiver, releasing a blocked bounded send.
        tx.send(batch).map_err(|_| cancelled())?;
        wake.request();
        Ok::<(), FsError>(())
    };
    check()?;
    let mut batch = Vec::with_capacity(256);
    let mut last_flush = Instant::now();
    let mut first = true;
    let summary = FilesystemProvider
        .list(&Location::Filesystem(path.clone()), cancel, &mut |item| {
            let ProviderEntry::Filesystem(entry) = item else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Native listing returned a virtual entry.",
                ));
            };
            batch.push(entry);
            // Flush the first batch early so something appears immediately, then in larger chunks.
            let limit = if first { 256 } else { 8192 };
            if batch.len() >= limit
                || (!batch.is_empty() && last_flush.elapsed() > Duration::from_millis(50))
            {
                send(std::mem::take(&mut batch))
                    .map_err(|error| io::Error::new(io::ErrorKind::Interrupted, error.detail))?;
                last_flush = Instant::now();
                first = false;
            }
            Ok(())
        })
        .map_err(|error| FsError::from_io(&path, &error))?;
    check()?;
    if !batch.is_empty() {
        send(batch)?;
    }
    Ok(Listed {
        skipped: summary.skipped,
        elapsed: start.elapsed(),
    })
}

#[cfg(test)]
mod tests;
