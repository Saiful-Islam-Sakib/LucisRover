use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

use lucis_rover_core::tasks::{self, CancelToken, Task, Wake};

use crate::winsearch::Coverage;

const WAIT: Duration = Duration::from_secs(3);
const ANSWER_POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Busy,
    Cancelled,
    Closed,
    TimedOut,
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("The previous Windows Search scope check is still finishing"),
            Self::Cancelled => f.write_str("The Windows Search scope check was cancelled"),
            Self::Closed => f.write_str("The Windows Search scope owner is unavailable"),
            Self::TimedOut => f.write_str(
                "The Windows Search scope check timed out; its native call may still be finishing",
            ),
            Self::Failed(error) => f.write_str(error),
        }
    }
}

type Answer = Result<Coverage, Error>;
type Read = Arc<dyn Fn(&Path, &CancelToken) -> Result<Coverage, String> + Send + Sync>;

struct Request {
    root: PathBuf,
    reply: SyncSender<Answer>,
    live: Arc<AtomicBool>,
    wake: Wake,
}

struct Waiting(Arc<AtomicBool>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone)]
pub(crate) struct Client {
    requests: SyncSender<Request>,
    wake: Wake,
}

impl Client {
    pub fn check(&self, root: &Path, cancel: &AtomicBool) -> Answer {
        self.check_until(root, cancel, WAIT)
    }

    fn check_until(&self, root: &Path, cancel: &AtomicBool, wait: Duration) -> Answer {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let live = Arc::new(AtomicBool::new(true));
        let _waiting = Waiting(live.clone());
        let request = Request {
            root: root.to_path_buf(),
            reply,
            live,
            wake: self.wake.clone(),
        };
        self.requests
            .try_send(request)
            .map_err(|error| match error {
                TrySendError::Full(_) => Error::Busy,
                TrySendError::Disconnected(_) => Error::Closed,
            })?;
        self.wake.request();
        let deadline = Instant::now() + wait;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(Error::TimedOut);
            };
            match answer.recv_timeout(remaining.min(ANSWER_POLL)) {
                Ok(answer) => {
                    return if cancel.load(Ordering::Acquire) {
                        Err(Error::Cancelled)
                    } else {
                        answer
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(if cancel.load(Ordering::Acquire) {
                        Error::Cancelled
                    } else {
                        Error::Closed
                    });
                }
            }
        }
    }
}

struct Running {
    request: Request,
    task: Task<Result<Coverage, String>>,
}

pub(crate) struct Queries {
    requests: SyncSender<Request>,
    incoming: Receiver<Request>,
    running: Option<Running>,
    read: Read,
    notices: Vec<String>,
}

impl Default for Queries {
    fn default() -> Self {
        Self::with_read(Arc::new(crate::winsearch::coverage))
    }
}

impl Queries {
    pub(crate) fn with_read(read: Read) -> Self {
        let (requests, incoming) = mpsc::sync_channel(1);
        Self {
            requests,
            incoming,
            running: None,
            read,
            notices: Vec::new(),
        }
    }

    pub fn client(&self, wake: &Wake) -> Client {
        Client {
            requests: self.requests.clone(),
            wake: wake.clone(),
        }
    }

    pub fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.task.cancel();
            Self::answer(&running.request, Err(Error::Cancelled), &mut self.notices);
            running.request.live.store(false, Ordering::Release);
        }
        while let Ok(request) = self.incoming.try_recv() {
            Self::answer(&request, Err(Error::Cancelled), &mut self.notices);
        }
    }

    pub fn poll(&mut self) -> Vec<String> {
        let mut notices = std::mem::take(&mut self.notices);
        if let Some(running) = &self.running
            && !running.request.live.load(Ordering::Acquire)
        {
            running.task.cancel();
        }
        if let Some(outcome) = self
            .running
            .as_mut()
            .and_then(|running| running.task.try_outcome())
        {
            let Some(running) = self.running.take() else {
                notices.push("Windows Search scope outcome lost its original request".into());
                return notices;
            };
            let mut errors = Vec::new();
            let coverage = match outcome.result {
                Ok(Ok(coverage)) => Some(coverage),
                Ok(Err(error)) => {
                    errors.push(error);
                    None
                }
                Err(error) => {
                    errors.push(error.to_string());
                    None
                }
            };
            if let Some(error) = outcome.exit_error {
                errors.push(error.to_string());
            }
            let answer = if errors.is_empty() {
                match coverage {
                    Some(Coverage::Cancelled) => Err(Error::Cancelled),
                    Some(coverage) => Ok(coverage),
                    None => Err(Error::Failed(
                        "Windows Search returned no scope outcome".into(),
                    )),
                }
            } else {
                Err(Error::Failed(format!(
                    "Windows Search scope check for {} failed:\n{}",
                    lucis_rover_core::path::display_path(&running.request.root),
                    errors.join("\n")
                )))
            };
            Self::answer(&running.request, answer, &mut notices);
        }
        while let Ok(request) = self.incoming.try_recv() {
            if !request.live.load(Ordering::Acquire) {
                continue;
            }
            if self.running.is_some() {
                Self::answer(&request, Err(Error::Busy), &mut notices);
                continue;
            }
            let (root, read) = (request.root.clone(), self.read.clone());
            let cancel = CancelToken::default();
            let worker_cancel = cancel.clone();
            match tasks::spawn("windows-search-scope", &request.wake, cancel, move || {
                if worker_cancel.is_cancelled() {
                    return Ok(Coverage::Cancelled);
                }
                read(&root, &worker_cancel)
            }) {
                Ok(task) => self.running = Some(Running { request, task }),
                Err(error) => Self::answer(
                    &request,
                    Err(Error::Failed(format!(
                        "Couldn't start Windows Search scope check: {error}"
                    ))),
                    &mut notices,
                ),
            }
        }
        if let Some(running) = &self.running {
            running
                .request
                .wake
                .request_after(Duration::from_millis(100));
        }
        notices
    }

    fn answer(request: &Request, answer: Answer, notices: &mut Vec<String>) {
        if let Err(Error::Failed(error)) = &answer {
            notices.push(error.clone());
        }
        if !request.live.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = request.reply.try_send(answer)
            && request.live.load(Ordering::Acquire)
        {
            notices.push(format!("Windows Search scope reply failed: {error}"));
        }
    }
}

#[cfg(test)]
mod tests;
