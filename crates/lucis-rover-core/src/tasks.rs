//! Named background tasks with cooperative cancellation and non-blocking result ownership.

use std::{
    any::Any,
    error::Error,
    fmt, io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

mod latest;
pub use latest::{LatestQuery, QueryOutcomes, QueryUpdate};

#[derive(Clone)]
pub struct Wake(Arc<dyn Fn(Duration) + Send + Sync>);

impl Wake {
    pub fn new(notify: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self(Arc::new(notify))
    }

    pub fn request(&self) {
        self.request_after(Duration::ZERO);
    }

    pub fn request_after(&self, delay: Duration) {
        (self.0)(delay);
    }
}

#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn flag(&self) -> &AtomicBool {
        self.0.as_ref()
    }
}

#[derive(Debug)]
pub enum TaskError {
    Spawn { name: String, error: io::Error },
    Panicked { name: String, message: String },
    Incomplete { name: String },
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn { name, error } => {
                write!(f, "Couldn't start background task '{name}': {error}")
            }
            Self::Panicked { name, message } => {
                write!(f, "Background task '{name}' panicked: {message}")
            }
            Self::Incomplete { name } => {
                write!(f, "Background task '{name}' stopped without a result.")
            }
        }
    }
}

impl Error for TaskError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Spawn { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// Work results and failures after they were produced are independent outcomes.
#[derive(Debug)]
pub struct TaskOutcome<T> {
    pub result: Result<T, TaskError>,
    pub exit_error: Option<TaskError>,
}

impl<T> TaskOutcome<T> {
    fn into_result(self) -> Result<T, TaskError> {
        match self.exit_error {
            Some(error) => Err(error),
            None => self.result,
        }
    }
}

pub struct Task<T: Send + 'static> {
    generation: u64,
    name: String,
    cancel: CancelToken,
    wake: Wake,
    queued: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    rx: Option<Receiver<Result<T, TaskError>>>,
    reaper: Sender<Retired>,
    report: Arc<dyn Fn(TaskError) + Send + Sync>,
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// The work must check its cloned token at cancellation-safe boundaries.
pub fn spawn<T: Send + 'static>(
    name: impl Into<String>,
    wake: &Wake,
    cancel: CancelToken,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<Task<T>, TaskError> {
    let name = name.into();
    let spawn_error = |error| TaskError::Spawn {
        name: name.clone(),
        error,
    };
    if name.is_empty() || name.contains('\0') {
        return Err(spawn_error(io::Error::new(
            io::ErrorKind::InvalidInput,
            "A task name must be nonempty and contain no NUL.",
        )));
    }
    let reaper = reaper_sender().map_err(spawn_error)?;
    let generation = NEXT_GENERATION
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| spawn_error(io::Error::other("Background task IDs are exhausted.")))?;
    let (tx, rx) = mpsc::channel();
    let queued = Arc::new(AtomicBool::new(false));
    let worker_queued = queued.clone();
    let worker_wake = wake.clone();
    let worker_name = name.clone();
    let handle = thread::Builder::new()
        .name(format!("lucis-{name}-{generation}"))
        .spawn(move || {
            let result =
                catch_unwind(AssertUnwindSafe(work)).map_err(|payload| TaskError::Panicked {
                    name: worker_name,
                    message: panic_message(payload),
                });
            if let Err(lost) = tx.send(result)
                && let Err(error) = lost.0
            {
                eprintln!("{error}");
            }
            worker_queued.store(true, Ordering::Release);
            worker_wake.request();
        })
        .map_err(spawn_error)?;
    Ok(Task {
        generation,
        name,
        cancel,
        wake: wake.clone(),
        queued,
        handle: Some(handle),
        rx: Some(rx),
        reaper,
        report: Arc::new(|error| eprintln!("{error}")),
    })
}

impl<T: Send + 'static> Task<T> {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Used for failures after the owner closes or deliberately detaches a message-producing task.
    pub fn on_failure(mut self, report: impl Fn(TaskError) + Send + Sync + 'static) -> Self {
        self.report = Arc::new(report);
        self
    }

    /// Returns one result only after the worker has exited, without blocking the caller.
    pub fn try_take(&mut self) -> Option<Result<T, TaskError>> {
        self.try_outcome().map(TaskOutcome::into_result)
    }

    /// Retains the work result even if the worker's subsequent wake/cleanup panics.
    pub fn try_outcome(&mut self) -> Option<TaskOutcome<T>> {
        if !self.handle.as_ref()?.is_finished() {
            // A queued result is not proof the worker has finished its wake/cleanup callbacks.
            if self.queued.load(Ordering::Acquire) {
                self.wake.request_after(Duration::from_millis(1));
            }
            return None;
        }
        let handle = self.handle.take()?;
        Some(collect_outcome(&self.name, self.rx.take(), handle.join()))
    }

    /// Transfers ownership to the cleanup service without cancelling the work.
    pub fn detach(mut self) {
        self.retire(false);
    }

    fn retire(&mut self, cancel: bool) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        if cancel {
            self.cancel.cancel();
        }
        let name = self.name.clone();
        let rx = self.rx.take();
        let report = self.report.clone();
        let wake = self.wake.clone();
        let completion = Box::new(move |joined| {
            if let Err(error) = collect(&name, rx, joined) {
                report_error(report.as_ref(), error);
                wake.request();
            }
        });
        if let Err(lost) = self.reaper.send(Retired { handle, completion }) {
            report_error(
                self.report.as_ref(),
                TaskError::Spawn {
                    name: self.name.clone(),
                    error: io::Error::other("The background task cleanup service stopped."),
                },
            );
            let retired = lost.0;
            if retired.handle.is_finished() {
                retired.reap();
            }
        }
    }
}

impl<T: Send + 'static> Drop for Task<T> {
    fn drop(&mut self) {
        self.retire(true);
    }
}

fn collect<T>(
    name: &str,
    rx: Option<Receiver<Result<T, TaskError>>>,
    joined: thread::Result<()>,
) -> Result<T, TaskError> {
    collect_outcome(name, rx, joined).into_result()
}

fn collect_outcome<T>(
    name: &str,
    rx: Option<Receiver<Result<T, TaskError>>>,
    joined: thread::Result<()>,
) -> TaskOutcome<T> {
    let exit_error = joined.err().map(|payload| TaskError::Panicked {
        name: name.into(),
        message: panic_message(payload),
    });
    let result = match rx {
        Some(rx) => rx
            .recv()
            .unwrap_or_else(|_| Err(TaskError::Incomplete { name: name.into() })),
        None => Err(TaskError::Incomplete { name: name.into() }),
    };
    TaskOutcome { result, exit_error }
}

pub fn panic_message(payload: Box<dyn Any + Send>) -> String {
    let payload = match payload.downcast::<String>() {
        Ok(message) => return *message,
        Err(payload) => payload,
    };
    match payload.downcast::<&str>() {
        Ok(message) => (*message).into(),
        Err(payload) => {
            // Opaque destructors can double-panic, including inside another catch_unwind.
            std::mem::forget(payload);
            "Non-string panic payload (retained without running its destructor)".into()
        }
    }
}

fn report_error(report: &(dyn Fn(TaskError) + Send + Sync), error: TaskError) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| report(error))) {
        eprintln!(
            "Background failure handler panicked: {}",
            panic_message(payload)
        );
    }
}

struct Retired {
    handle: JoinHandle<()>,
    completion: Box<dyn FnOnce(thread::Result<()>) + Send>,
}

impl Retired {
    fn reap(self) {
        let joined = self.handle.join();
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| (self.completion)(joined))) {
            eprintln!("Background cleanup panicked: {}", panic_message(payload));
        }
    }
}

struct Reaper {
    tx: Sender<Retired>,
    worker: JoinHandle<()>,
}

static REAPER: Mutex<Option<Reaper>> = Mutex::new(None);

fn reaper_sender() -> io::Result<Sender<Retired>> {
    let mut state = REAPER
        .lock()
        .map_err(|_| io::Error::other("Background task cleanup state is poisoned."))?;
    if let Some(reaper) = state.as_ref() {
        if reaper.worker.is_finished() {
            return Err(io::Error::other(
                "Background task cleanup stopped unexpectedly.",
            ));
        }
        return Ok(reaper.tx.clone());
    }
    let (tx, rx) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("lucis-task-cleanup".into())
        .spawn(move || reap(rx))?;
    *state = Some(Reaper {
        tx: tx.clone(),
        worker,
    });
    Ok(tx)
}

fn reap(rx: Receiver<Retired>) {
    let mut pending = Vec::<Retired>::new();
    let mut disconnected = false;
    loop {
        if disconnected {
            if pending.is_empty() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        } else {
            let next = if pending.is_empty() {
                rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(Duration::from_millis(20))
            };
            match next {
                Ok(task) => pending.push(task),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
            }
            for _ in 0..255 {
                match rx.try_recv() {
                    Ok(task) => pending.push(task),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        let mut i = 0;
        while i < pending.len() {
            if pending[i].handle.is_finished() {
                pending.swap_remove(i).reap();
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn take<T: Send + 'static>(task: &mut Task<T>) -> Result<T, TaskError> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = task.try_take() {
                return result;
            }
            assert!(Instant::now() < deadline, "task timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn outcome<T: Send + 'static>(task: &mut Task<T>) -> TaskOutcome<T> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = task.try_outcome() {
                return result;
            }
            assert!(Instant::now() < deadline, "task outcome timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn completed_results_survive_late_failure_but_still_wait_for_actual_exit() {
        let (queued_tx, queued_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let wake = Wake::new(move |delay| {
            if delay.is_zero() {
                queued_tx.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
                panic!("controlled final wake failure");
            }
        });
        let mut task = spawn("completed-effect", &wake, CancelToken::default(), || 42).unwrap();
        queued_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(task.try_outcome().is_none());
        release_tx.send(()).unwrap();
        let result = outcome(&mut task);
        assert_eq!(result.result.unwrap(), 42);
        let error = result.exit_error.unwrap().to_string();
        assert!(error.contains("completed-effect") && error.contains("final wake failure"));
        assert!(task.try_outcome().is_none());
    }

    #[test]
    fn both_failures_survive_without_changing_legacy_error_precedence() {
        for keep_both in [false, true] {
            let wake = Wake::new(|delay| {
                if delay.is_zero() {
                    panic!("controlled exit failure");
                }
            });
            let mut task = spawn::<()>("two-failures", &wake, CancelToken::default(), || {
                panic!("original work failure");
            })
            .unwrap();
            if keep_both {
                let result = outcome(&mut task);
                assert!(
                    result
                        .result
                        .unwrap_err()
                        .to_string()
                        .contains("original work failure")
                );
                assert!(
                    result
                        .exit_error
                        .unwrap()
                        .to_string()
                        .contains("controlled exit failure")
                );
            } else {
                assert!(
                    take(&mut task)
                        .unwrap_err()
                        .to_string()
                        .contains("controlled exit failure")
                );
            }
        }
    }

    #[test]
    fn queued_completion_waits_for_the_worker_to_exit() {
        let (queued_tx, queued_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let wake = Wake::new(move |delay| {
            if delay.is_zero() {
                queued_tx.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
        });
        let mut task = spawn("completion", &wake, CancelToken::default(), || 42).unwrap();
        queued_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(task.try_take().is_none());
        release_tx.send(()).unwrap();
        assert_eq!(take(&mut task).unwrap(), 42);
        assert!(task.try_take().is_none());
    }

    #[test]
    fn dropping_an_active_task_cancels_without_waiting_for_it() {
        let (started_tx, started_rx) = mpsc::channel();
        let (cancelled_tx, cancelled_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (exited_tx, exited_rx) = mpsc::channel();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = spawn("cancel", &Wake::new(|_| {}), cancel, move || {
            started_tx.send(()).unwrap();
            while !worker_cancel.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            cancelled_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            exited_tx.send(()).unwrap();
        })
        .unwrap();
        started_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(task);
        cancelled_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        release_tx.send(()).unwrap();
        exited_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn active_panics_are_named_error_results() {
        let mut task = spawn(
            "failed-read",
            &Wake::new(|_| {}),
            CancelToken::default(),
            || {
                panic!("controlled read failure");
            },
        )
        .unwrap();
        match take(&mut task) {
            Err(TaskError::Panicked { name, message }) => {
                assert_eq!(name, "failed-read");
                assert_eq!(message, "controlled read failure");
            }
            _ => panic!("expected a named panic result"),
        }
    }

    #[test]
    fn panic_payload_cleanup_cannot_escape_error_reporting() {
        struct RecursivePayload(Arc<AtomicBool>);
        impl Drop for RecursivePayload {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
                std::panic::panic_any(RecursivePayload(self.0.clone()));
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let outcome = catch_unwind(|| panic_message(Box::new(RecursivePayload(dropped.clone()))));
        match outcome {
            Ok(message) => {
                assert!(message.contains("retained"));
                assert!(!dropped.load(Ordering::Acquire));
            }
            Err(payload) => {
                std::mem::forget(payload);
                panic!("panic payload cleanup escaped its boundary");
            }
        }
    }

    #[test]
    fn dropped_worker_panics_reach_the_failure_handler() {
        let (busy_tx, busy_rx) = mpsc::channel();
        spawn(
            "busy-native-call",
            &Wake::new(|_| {}),
            CancelToken::default(),
            move || {
                busy_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            },
        )
        .unwrap()
        .detach();
        let (release_tx, release_rx) = mpsc::channel();
        let (error_tx, error_rx) = mpsc::channel();
        let task = spawn(
            "closed-view",
            &Wake::new(|_| {}),
            CancelToken::default(),
            move || {
                release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                panic!("late failure");
            },
        )
        .unwrap()
        .on_failure(move |error| {
            error_tx.send(error.to_string()).unwrap();
        });
        drop(task);
        release_tx.send(()).unwrap();
        let error = error_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        busy_tx.send(()).unwrap();
        assert!(error.contains("closed-view") && error.contains("late failure"));
    }

    #[test]
    fn detached_message_tasks_are_not_cancelled() {
        let (release_tx, release_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = spawn("message", &Wake::new(|_| {}), cancel, move || {
            release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            result_tx.send(worker_cancel.is_cancelled()).unwrap();
        })
        .unwrap();
        task.detach();
        release_tx.send(()).unwrap();
        assert!(!result_rx.recv_timeout(Duration::from_secs(3)).unwrap());
    }

    #[test]
    fn invalid_names_fail_before_the_work_starts() {
        let started = Arc::new(AtomicBool::new(false));
        let worker_started = started.clone();
        let result = spawn(
            "invalid\0name",
            &Wake::new(|_| {}),
            CancelToken::default(),
            move || {
                worker_started.store(true, Ordering::Release);
            },
        );
        assert!(matches!(
            result,
            Err(TaskError::Spawn { error, .. }) if error.kind() == io::ErrorKind::InvalidInput
        ));
        assert!(!started.load(Ordering::Acquire));
    }
}
