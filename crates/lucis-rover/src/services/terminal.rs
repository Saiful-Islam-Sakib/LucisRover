//! A terminal session retains its console and all workers through actual shutdown.

use std::{
    io::{Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread,
    time::Duration,
};

use super::tasks::{self, CancelToken, Task, TaskOutcome, Wake};

mod backend;
mod shells;

pub(crate) use shells::{Probe, Shell, location_command, wsl_shells};
#[cfg(test)]
mod tests;

const SCROLLBACK: usize = 5000;
const INPUT_LIMIT: usize = 64 * 1024;
const ERROR_LIMIT: usize = 8;

#[derive(Default)]
pub(crate) struct Cb {
    pub title: String,
    pub replies: Vec<u8>,
    overflow: bool,
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).chars().take(4096).collect();
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        if command == 'n' && i1.is_none() && params.first().and_then(|p| p.first()) == Some(&6) {
            let (row, col) = screen.cursor_position();
            let reply = format!("\x1b[{};{}R", row + 1, col + 1);
            if self.replies.len() + reply.len() <= INPUT_LIMIT {
                self.replies.extend_from_slice(reply.as_bytes());
            } else {
                self.overflow = true;
            }
        }
    }
}

pub(crate) type Parser = vt100::Parser<Cb>;
type Completion = Result<(), String>;

pub(crate) fn nz(value: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(value.max(1)).unwrap_or(std::num::NonZeroU16::MIN)
}

trait Console: Send {
    fn resize(&self, rows: u16, cols: u16) -> Completion;
    fn close(&mut self) -> Completion;
}

trait Process: Send + Sync {
    fn poll(&self) -> Result<Option<u32>, String>;
    fn terminate(&self) -> Completion;
    fn wait(&self) -> Result<u32, String>;
}

struct Opened {
    console: Box<dyn Console>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    spawn: Box<dyn FnOnce() -> Result<Arc<dyn Process>, String> + Send>,
    shell: Shell,
}

enum Input {
    Write(Vec<u8>),
    Resize(u16, u16),
}

enum Startup {
    Shell(Shell),
    Stopped,
}

#[derive(Default)]
struct Inner {
    console: Option<Arc<Mutex<Box<dyn Console>>>>,
    console_closed: bool,
    process: Option<Arc<dyn Process>>,
    reader: Option<Task<Completion>>,
    writer: Option<Task<Completion>>,
    exit: Option<u32>,
    errors: Vec<String>,
    unreported: bool,
    poisoned: bool,
}

impl Inner {
    fn report(&mut self, error: impl Into<String>) {
        let error = error.into();
        let mut bounded: String = error.chars().take(4096).collect();
        if bounded.len() < error.len() {
            bounded.push_str(" [diagnostic truncated]");
        }
        if self.errors.contains(&bounded) {
            return;
        }
        if self.errors.len() < ERROR_LIMIT {
            self.errors.push(bounded);
            self.unreported = true;
        } else if self.errors.len() == ERROR_LIMIT {
            self.errors
                .push("Further terminal diagnostics were omitted.".into());
            self.unreported = true;
        }
    }

    fn busy(&self) -> bool {
        self.reader.is_some()
            || self.writer.is_some()
            || (!self.console_closed && self.console.is_some())
            || (self.process.is_some() && self.exit.is_none())
    }

    fn needs_shutdown(&self) -> bool {
        !self.console_closed || (self.process.is_some() && self.exit.is_none())
    }
}

struct Shared {
    inner: Mutex<Inner>,
    stop: CancelToken,
}

impl Shared {
    fn owned(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(inner) => inner,
            Err(poison) => {
                // Rust-owned handles/tasks remain valid after a logic panic. Recover only
                // lifetime management; ordinary input and resize are disabled below.
                let mut inner = poison.into_inner();
                inner.poisoned = true;
                inner.report(
                    "Terminal worker state is poisoned. Resources are retained for shutdown; restart the terminal before sending more input.",
                );
                inner
            }
        }
    }

    fn report(&self, error: impl Into<String>) {
        self.owned().report(error);
    }
}

#[derive(Default)]
pub(crate) struct Update {
    pub notices: Vec<String>,
    pub failed: bool,
}

pub(crate) struct Session {
    pub parser: Arc<Mutex<Parser>>,
    /// The shell that started; `None` until it has.
    pub shell: Option<Shell>,
    shared: Arc<Shared>,
    input: SyncSender<Input>,
    start: Option<Task<Result<Startup, String>>>,
    close: Option<Task<Completion>>,
    wake: Wake,
    blocked: bool,
    closing: bool,
    close_failed: bool,
    error: Option<String>,
}

impl Session {
    pub fn spawn(
        shell: Option<Shell>,
        cwd: &Path,
        rows: u16,
        cols: u16,
        wake: &Wake,
    ) -> Result<Self, String> {
        let cwd = cwd.to_path_buf();
        Self::spawn_using(rows, cols, wake, move || {
            backend::open(shell.as_ref(), &cwd, rows, cols)
        })
    }

    fn spawn_using(
        rows: u16,
        cols: u16,
        wake: &Wake,
        open: impl FnOnce() -> Result<Opened, String> + Send + 'static,
    ) -> Result<Self, String> {
        let parser = Arc::new(Mutex::new(Parser::new_with_callbacks(
            nz(rows),
            nz(cols),
            SCROLLBACK,
            Cb::default(),
        )));
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner::default()),
            stop: CancelToken::default(),
        });
        let (input, commands) = mpsc::sync_channel(16);
        let worker = shared.clone();
        let screen = parser.clone();
        let worker_wake = wake.clone();
        let start = tasks::spawn("terminal-start", wake, CancelToken::default(), move || {
            start(open, worker, screen, commands, worker_wake)
        })
        .map_err(|error| error.to_string())?;
        Ok(Self {
            parser,
            shell: None,
            shared,
            input,
            start: Some(start),
            close: None,
            wake: wake.clone(),
            blocked: false,
            closing: false,
            close_failed: false,
            error: None,
        })
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn report(&self, error: impl Into<String>) {
        let changed = {
            let mut inner = self.shared.owned();
            let before = inner.errors.len();
            inner.report(error);
            inner.errors.len() != before
        };
        if changed {
            self.wake.request();
        }
    }

    pub fn exited(&self) -> bool {
        self.exit_code().is_some()
    }

    pub fn exit_code(&self) -> Option<u32> {
        self.shared.owned().exit
    }

    pub fn is_busy(&self) -> bool {
        if self.start.is_some() || self.close.is_some() {
            return true;
        }
        match self.shared.inner.try_lock() {
            Ok(inner) => inner.busy(),
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Poisoned(poison)) => poison.into_inner().busy(),
        }
    }

    pub fn removable(&self) -> bool {
        self.closing && !self.close_failed && !self.is_busy() && self.shared.owned().console_closed
    }

    pub fn stopping(&self) -> bool {
        self.closing
    }

    pub fn begin_shutdown(&mut self) {
        self.blocked = true;
    }

    pub fn keep_running(&mut self) {
        self.blocked = false;
    }

    pub fn request_close(&mut self) {
        self.blocked = true;
        self.closing = true;
        self.close_failed = false;
        self.shared.stop.cancel();
        self.wake.request();
    }

    pub fn send(&self, bytes: &[u8]) -> Completion {
        if bytes.len() > INPUT_LIMIT {
            return self.reject("Terminal input is limited to 64 KiB per key/paste request.");
        }
        self.queue(Input::Write(bytes.to_vec()))
    }

    pub fn resize(&self, rows: u16, cols: u16) -> Completion {
        self.queue(Input::Resize(rows, cols))
    }

    fn reject(&self, error: &str) -> Completion {
        self.report(error);
        Err(error.into())
    }

    fn queue(&self, input: Input) -> Completion {
        if self.blocked || self.closing {
            return self.reject(
                "Terminal input is paused during shutdown. Keep running does not revive a shell already being stopped.",
            );
        }
        let (poisoned, process, exited) = {
            let inner = self.shared.owned();
            (
                inner.poisoned,
                inner.process.is_some(),
                inner.exit.is_some(),
            )
        };
        if poisoned || self.parser.is_poisoned() {
            return self.reject("Terminal input is disabled after a worker-state failure.");
        }
        if self.start.is_none() && !process {
            return self
                .reject("Terminal startup failed; close or restart it before sending input.");
        }
        if exited {
            return self.reject(
                "The original terminal shell has exited; restart it before sending input.",
            );
        }
        match self.input.try_send(input) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => self.reject(
                "Terminal input queue is full; this request was not queued. Wait before retrying.",
            ),
            Err(TrySendError::Disconnected(_)) => {
                self.reject("The terminal input worker has exited; this request was not queued.")
            }
        }
    }

    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        if let Some(outcome) = self.start.as_mut().and_then(Task::try_outcome) {
            self.start = None;
            match outcome.result {
                Ok(Ok(Startup::Shell(shell))) => self.shell = Some(shell),
                Ok(Ok(Startup::Stopped)) => {}
                Ok(Err(error)) => self.shared.report(error),
                Err(error) => self.shared.report(format!(
                    "{error}. Any created console and workers remain owned until shutdown."
                )),
            }
            if let Some(error) = outcome.exit_error {
                self.shared.report(error.to_string());
            }
        }
        {
            let mut inner = self.shared.owned();
            poll_worker(&mut inner, true);
            poll_worker(&mut inner, false);
        }
        if let Some(outcome) = self.close.as_mut().and_then(Task::try_outcome) {
            self.close = None;
            let mut inner = self.shared.owned();
            let errors = completion_errors(outcome);
            self.close_failed |= !errors.is_empty();
            for error in errors {
                inner.report(format!("Terminal shutdown failed: {error}"));
            }
        }
        if self.closing
            && !self.close_failed
            && self.start.is_none()
            && self.close.is_none()
            && self.shared.owned().needs_shutdown()
        {
            let shared = self.shared.clone();
            match tasks::spawn(
                "terminal-close",
                &self.wake,
                CancelToken::default(),
                move || stop(&shared),
            ) {
                Ok(close) => self.close = Some(close),
                Err(error) => {
                    self.close_failed = true;
                    self.shared.report(error.to_string());
                }
            }
        }
        {
            let mut inner = self.shared.owned();
            if inner.unreported {
                inner.unreported = false;
                let error = inner.errors.join("\n");
                update.notices.push(error.clone());
                self.error = Some(error);
                update.failed = true;
            }
        }
        self.close_failed |= update.failed && self.closing;
        if (self.closing || self.start.is_some()) && self.is_busy() {
            self.wake.request_after(Duration::from_millis(100));
        }
        update
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.is_busy() {
            return;
        }
        self.shared.stop.cancel();
        let mut start = self.start.take();
        let mut close = self.close.take();
        let shared = self.shared.clone();
        let owned = self.shared.clone();
        match tasks::spawn(
            "terminal-retired-cleanup",
            &self.wake,
            CancelToken::default(),
            move || {
                wait_retired(&mut start);
                wait_retired(&mut close);
                if shared.owned().needs_shutdown()
                    && let Err(error) = stop(&shared)
                {
                    shared.report(format!("Retired terminal shutdown failed: {error}"));
                    eprintln!("{}", shared.owned().errors.join("\n"));
                    return;
                }
                loop {
                    let mut inner = shared.owned();
                    poll_worker(&mut inner, true);
                    poll_worker(&mut inner, false);
                    if inner.reader.is_none() && inner.writer.is_none() {
                        if !inner.errors.is_empty() {
                            eprintln!("{}", inner.errors.join("\n"));
                        }
                        return;
                    }
                    drop(inner);
                    thread::sleep(Duration::from_millis(10));
                }
            },
        ) {
            Ok(task) => task.detach(),
            Err(error) => {
                eprintln!(
                    "{error}. Emergency terminal cleanup could not start; native ownership is retained until process exit."
                );
                // Do not synchronously close ConPTY on a dying UI thread when no worker
                // could be started to drain it. This is only an emergency spawn failure.
                std::mem::forget(owned);
            }
        }
    }
}

fn wait_retired<T: Send + 'static>(task: &mut Option<Task<Result<T, String>>>) {
    while let Some(worker) = task {
        if let Some(outcome) = worker.try_outcome() {
            match outcome.result {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("{error}"),
                Err(error) => eprintln!("{error}"),
            }
            if let Some(error) = outcome.exit_error {
                eprintln!("{error}");
            }
            *task = None;
        } else {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn completion_errors(outcome: TaskOutcome<Completion>) -> Vec<String> {
    let mut errors = Vec::new();
    match outcome.result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => errors.push(error),
        Err(error) => errors.push(error.to_string()),
    }
    errors.extend(outcome.exit_error.map(|error| error.to_string()));
    errors
}

fn poll_worker(inner: &mut Inner, reader: bool) {
    let task = if reader {
        &mut inner.reader
    } else {
        &mut inner.writer
    };
    if let Some(outcome) = task.as_mut().and_then(Task::try_outcome) {
        *task = None;
        for error in completion_errors(outcome) {
            inner.report(error);
        }
    }
}

fn start(
    open: impl FnOnce() -> Result<Opened, String>,
    shared: Arc<Shared>,
    parser: Arc<Mutex<Parser>>,
    input: Receiver<Input>,
    wake: Wake,
) -> Result<Startup, String> {
    if shared.stop.is_cancelled() {
        return Ok(Startup::Stopped);
    }
    let Opened {
        console,
        reader,
        writer,
        spawn,
        shell,
    } = open()?;
    shared.owned().console = Some(Arc::new(Mutex::new(console)));
    let (replies, responses) = mpsc::sync_channel(8);
    let reading = shared.clone();
    let reader_wake = wake.clone();
    let reader = tasks::spawn("terminal-read", &wake, CancelToken::default(), move || {
        read(reader, parser, replies, reading, reader_wake)
    })
    .map_err(|error| error.to_string())?;
    shared.owned().reader = Some(reader);
    let writing = shared.clone();
    let writer_wake = wake.clone();
    let writer = tasks::spawn("terminal-write", &wake, CancelToken::default(), move || {
        write(writer, input, responses, writing, writer_wake)
    })
    .map_err(|error| error.to_string())?;
    shared.owned().writer = Some(writer);
    if shared.stop.is_cancelled() {
        return Ok(Startup::Stopped);
    }
    let process = spawn()?;
    shared.owned().process = Some(process);
    Ok(Startup::Shell(shell))
}

fn stop(shared: &Shared) -> Completion {
    let process = shared.owned().process.clone();
    if let Some(process) = &process {
        process.terminate()?;
    }
    let console = shared.owned().console.clone();
    if let Some(console) = console {
        let mut console = match console.lock() {
            Ok(console) => console,
            Err(poison) => {
                shared.report(
                    "Native terminal state is poisoned; only shutdown of its retained resources is being attempted.",
                );
                poison.into_inner()
            }
        };
        console.close()?;
    }
    {
        let mut inner = shared.owned();
        inner.console = None;
        inner.console_closed = true;
    }
    if let Some(process) = process {
        let code = process.wait()?;
        shared.owned().exit = Some(code);
    }
    Ok(())
}

fn read(
    mut reader: Box<dyn Read + Send>,
    parser: Arc<Mutex<Parser>>,
    replies: SyncSender<Vec<u8>>,
    shared: Arc<Shared>,
    wake: Wake,
) -> Completion {
    let mut buffer = [0; 16 * 1024];
    let mut failed = false;
    let mut wake_failed = false;
    let mut reply_failed = false;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
            Err(error) => return Err(format!("Terminal output read failed: {error}")),
        };
        if shared.stop.is_cancelled() || failed {
            continue;
        }
        // A parser/wake failure must not abandon output draining and deadlock ConPTY close.
        let parsed = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, String> {
            let mut parser = parser
                .lock()
                .map_err(|_| "Terminal screen lock is poisoned.".to_owned())?;
            parser.process(&buffer[..count]);
            let callbacks = parser.callbacks_mut();
            if std::mem::take(&mut callbacks.overflow) {
                return Err("Terminal cursor-query response budget was exceeded.".into());
            }
            Ok(std::mem::take(&mut callbacks.replies))
        }));
        match parsed {
            Ok(Ok(response)) if !response.is_empty() && !reply_failed => {
                if let Err(error) = replies.try_send(response) {
                    reply_failed = true;
                    if !shared.stop.is_cancelled() {
                        shared.report(format!(
                            "Terminal query response was not queued: {error}. Output continues draining."
                        ));
                    }
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                failed = true;
                shared.report(format!(
                    "{error} Output continues draining; restart the terminal."
                ));
            }
            Err(payload) => {
                failed = true;
                shared.report(format!(
                    "Terminal screen parser failed: {}. Output continues draining; restart the terminal.",
                    tasks::panic_message(payload)
                ));
            }
        }
        if !wake_failed && let Err(payload) = catch_unwind(AssertUnwindSafe(|| wake.request())) {
            wake_failed = true;
            shared.report(format!(
                "Terminal output wake failed: {}. Output continues draining.",
                tasks::panic_message(payload)
            ));
        }
    }
}

fn write(
    mut writer: Box<dyn Write + Send>,
    input: Receiver<Input>,
    replies: Receiver<Vec<u8>>,
    shared: Arc<Shared>,
    wake: Wake,
) -> Completion {
    let mut poll_error: Option<String> = None;
    loop {
        if shared.stop.is_cancelled() {
            return Ok(());
        }
        let process = shared.owned().process.clone();
        if let Some(process) = &process {
            match process.poll() {
                Ok(Some(code)) => {
                    let changed = {
                        let mut inner = shared.owned();
                        inner.exit.replace(code).is_none()
                    };
                    if changed {
                        wake.request();
                    }
                }
                Ok(None) => poll_error = None,
                Err(error) => {
                    if poll_error.as_deref() != Some(error.as_str()) {
                        shared.report(format!(
                            "Terminal process polling failed: {error}. Its original owner is retained."
                        ));
                        wake.request();
                    }
                    poll_error = Some(error);
                }
            }
        }
        match replies.try_recv() {
            Ok(reply) => {
                write_bytes(writer.as_mut(), &reply, &shared)?;
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }
        if process.is_none() {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        match input.recv_timeout(Duration::from_millis(25)) {
            Ok(Input::Write(bytes)) => write_bytes(writer.as_mut(), &bytes, &shared)?,
            Ok(Input::Resize(rows, cols)) => {
                let console = {
                    let inner = shared.owned();
                    if inner.poisoned {
                        return Err("Terminal resize disabled after a worker-state failure.".into());
                    }
                    inner.console.clone()
                };
                if let Some(console) = console {
                    console
                        .lock()
                        .map_err(|_| "Native terminal resize state is poisoned.".to_owned())?
                        .resize(rows, cols)?;
                } else if !shared.stop.is_cancelled() {
                    return Err("Terminal console was released before resizing.".into());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return if shared.stop.is_cancelled() {
                    Ok(())
                } else {
                    Err("Terminal input owner closed before shutdown.".into())
                };
            }
        }
    }
}

fn write_bytes(writer: &mut dyn Write, bytes: &[u8], shared: &Shared) -> Completion {
    match writer.write_all(bytes).and_then(|()| writer.flush()) {
        Ok(()) => Ok(()),
        Err(_) if shared.stop.is_cancelled() => Ok(()),
        Err(error) => Err(format!(
            "Terminal input write failed: {error}. Input may be partial; it was not replayed."
        )),
    }
}
