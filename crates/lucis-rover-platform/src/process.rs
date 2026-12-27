use std::{
    ffi::OsString,
    fmt,
    io::{self, Read},
    os::windows::{
        io::{AsRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, HANDLE},
    System::{Pipes::PeekNamedPipe, Threading::CREATE_SUSPENDED},
};

mod job;
mod owned;
mod running;
mod startup;

use job::Job;
pub use owned::OwnedProcess;
pub use running::RunningProcess;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

/// Starts an independent application with process-lifetime copies of the supplied file
/// leases. Its original thread cannot run before the handoff; no PID is reopened.
pub fn spawn_retaining_files(
    cmd: &mut Command,
    files: &[&crate::fs::FileReference],
) -> io::Result<Child> {
    let mut child = cmd.creation_flags(CREATE_SUSPENDED.0).spawn()?;
    let protected = (|| {
        let primary = startup::primary_thread(&mut child)?;
        for file in files {
            file.retain_in_child(&child)?;
        }
        startup::resume(&primary)
    })();
    if let Err(error) = protected {
        return Err(match child.kill().and_then(|()| child.wait()) {
            Ok(_) => error,
            Err(cleanup) => io::Error::other(format!(
                "{error}; couldn't confirm cleanup of the newly created application: {cleanup}"
            )),
        });
    }
    Ok(child)
}

/// Lowers the calling worker's CPU and I/O priority, retaining the existing optional policy.
pub fn background_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
    };
    // SAFETY: the current-thread pseudo handle and documented background-mode flag are valid.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

#[derive(Debug)]
pub enum RunError {
    Start {
        program: OsString,
        source: io::Error,
    },
    Io {
        operation: &'static str,
        source: io::Error,
    },
    Cancelled,
    TimedOut,
    OutputLimit {
        limit: usize,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start { program, source } => write!(f, "Couldn't start {program:?}: {source}"),
            Self::Io { operation, source } => write!(f, "Couldn't {operation}: {source}"),
            Self::Cancelled => f.write_str("Cancelled."),
            Self::TimedOut => f.write_str("It took too long and was stopped."),
            Self::OutputLimit { limit } => {
                write!(f, "Output exceeded the {limit}-byte limit and was stopped.")
            }
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Start { source, .. } | Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub struct Captured {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

struct ContainedChild {
    child: Child,
    job: Job,
    assigned: bool,
    cleaned: bool,
}

impl ContainedChild {
    fn stop(&mut self) -> io::Result<()> {
        if self.cleaned {
            return Ok(());
        }
        if self.assigned {
            self.job.stop(&mut self.child)?;
        } else {
            self.child.kill()?;
            self.child.wait()?;
        }
        self.cleaned = true;
        Ok(())
    }

    fn complete<T>(&mut self, result: Result<T, RunError>) -> Result<T, RunError> {
        if let Err(cleanup) = self.stop() {
            let source = match &result {
                Ok(_) => cleanup,
                Err(error) => io::Error::other(format!("{error}; cleanup also failed: {cleanup}")),
            };
            return Err(failure("stop the background process", source));
        }
        result
    }
}

impl Drop for ContainedChild {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("Couldn't finish owned background-process cleanup: {error}");
        }
    }
}

fn suspended_child(
    cmd: &mut Command,
    before_assign: impl FnOnce(&Child, &Job) -> io::Result<()>,
) -> Result<(ContainedChild, OwnedHandle), RunError> {
    let job = Job::new().map_err(|error| failure("create a background-process job", error))?;
    let child = cmd
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| RunError::Start {
            program: cmd.get_program().to_owned(),
            source,
        })?;
    let mut process = ContainedChild {
        child,
        job,
        assigned: false,
        cleaned: false,
    };
    let result = (|| {
        before_assign(&process.child, &process.job)
            .and_then(|_| process.job.assign(&process.child))
            .map_err(|error| failure("manage the background process", error))?;
        process.assigned = true;
        process
            .job
            .track_primary(&process.child)
            .map_err(|error| failure("retain the original background process", error))?;
        startup::primary_thread(&mut process.child)
            .map_err(|error| failure("identify the suspended background thread", error))
    })();
    match result {
        Ok(primary) => Ok((process, primary)),
        Err(error) => process.complete(Err(error)),
    }
}

fn failure(operation: &'static str, source: io::Error) -> RunError {
    RunError::Io { operation, source }
}

/// Reads only available pipe bytes, so an inherited pipe cannot block the timeout/cancel loop.
/// The private process job is stopped before returning.
pub fn capture(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    max_output: usize,
) -> Result<Captured, RunError> {
    let output = capture_bytes(cmd, timeout, cancel, max_output)?;
    Ok(Captured {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Preserves native output (including UTF-16) under the same process and output bounds.
pub fn capture_bytes(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    max_output: usize,
) -> Result<Output, RunError> {
    capture_bytes_using(cmd, timeout, cancel, max_output, |_, _| Ok(()))
}

#[derive(Debug)]
pub struct MutationOutput {
    pub output: Output,
    pub truncated: bool,
}

/// Drains an accepted command and waits for every contained process to exit without a
/// timeout or output-overflow cancellation. Fatal I/O failures still have unconfirmed effects.
pub fn capture_mutation(cmd: &mut Command, max_output: usize) -> Result<MutationOutput, RunError> {
    capture_using(
        cmd,
        Policy {
            timeout: None,
            cancel: None,
            max_output,
            drain_excess: true,
            wait_descendants: true,
        },
        |_, _| Ok(()),
    )
}

/// Like [`capture_mutation`], but stopped after `timeout`. Only for commands whose result is
/// already reported as unconfirmed when stopped (a WSL client whose Linux-side action may go on):
/// never for a disk format or an installer, where stopping partway is worse than waiting.
pub fn capture_mutation_within(
    cmd: &mut Command,
    max_output: usize,
    timeout: Duration,
) -> Result<MutationOutput, RunError> {
    capture_using(
        cmd,
        Policy {
            timeout: Some(timeout),
            cancel: None,
            max_output,
            drain_excess: true,
            wait_descendants: true,
        },
        |_, _| Ok(()),
    )
}

#[derive(Clone, Copy)]
struct Policy<'a> {
    timeout: Option<Duration>,
    cancel: Option<&'a AtomicBool>,
    max_output: usize,
    drain_excess: bool,
    wait_descendants: bool,
}

impl Policy<'_> {
    fn check(self, started: Instant) -> Result<(), RunError> {
        if self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(RunError::Cancelled);
        }
        if self
            .timeout
            .is_some_and(|timeout| started.elapsed() >= timeout)
        {
            return Err(RunError::TimedOut);
        }
        Ok(())
    }
}

fn capture_bytes_using(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    max_output: usize,
    before_assign: impl FnOnce(&Child, &Job) -> io::Result<()>,
) -> Result<Output, RunError> {
    capture_using(
        cmd,
        Policy {
            timeout: Some(timeout),
            cancel,
            max_output,
            drain_excess: false,
            wait_descendants: false,
        },
        before_assign,
    )
    .map(|captured| captured.output)
}

fn capture_using(
    cmd: &mut Command,
    policy: Policy<'_>,
    before_assign: impl FnOnce(&Child, &Job) -> io::Result<()>,
) -> Result<MutationOutput, RunError> {
    let started = Instant::now();
    policy.check(started)?;
    let (mut process, primary) = suspended_child(cmd, before_assign)?;
    let result = (|| {
        policy.check(started)?;
        startup::resume(&primary)
            .map_err(|error| failure("resume the contained background process", error))?;
        collect(&mut process.child, &mut process.job, started, policy)
    })();
    process.complete(result)
}

fn collect(
    child: &mut Child,
    job: &mut Job,
    started: Instant,
    policy: Policy<'_>,
) -> Result<MutationOutput, RunError> {
    let missing_pipe = || {
        failure(
            "capture process output",
            io::Error::other("Missing output pipe"),
        )
    };
    let mut stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let mut stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    let (mut out, mut err, mut total) = (Vec::new(), Vec::new(), 0);
    let mut truncated = false;
    let mut status = None;
    loop {
        policy.check(started)?;
        if status.is_none() {
            status = child
                .try_wait()
                .map_err(|e| failure("check the background process", e))?;
        }
        // Check before draining so the last child's final output cannot arrive after the check.
        let tree_finished = job
            .poll_completion()
            .map_err(|error| failure("check delegated background-process completion", error))?;
        let finished = status.is_some() && (!policy.wait_descendants || tree_finished);
        let read_out = drain(&mut stdout, &mut out, &mut total, policy, &mut truncated)?;
        let read_err = drain(&mut stderr, &mut err, &mut total, policy, &mut truncated)?;
        if let Some(status) = status
            && finished
            && !read_out
            && !read_err
        {
            return Ok(MutationOutput {
                output: Output {
                    status,
                    stdout: out,
                    stderr: err,
                },
                truncated,
            });
        }
        if !read_out && !read_err {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn drain(
    pipe: &mut (impl Read + AsRawHandle),
    bytes: &mut Vec<u8>,
    total: &mut usize,
    policy: Policy<'_>,
    truncated: &mut bool,
) -> Result<bool, RunError> {
    let mut buffer = [0; 16 * 1024];
    let read = read_pipe(pipe, &mut buffer)?;
    let retained = read.min(policy.max_output.saturating_sub(*total));
    if retained < read {
        if !policy.drain_excess {
            return Err(RunError::OutputLimit {
                limit: policy.max_output,
            });
        }
        *truncated = true;
    }
    bytes.extend_from_slice(&buffer[..retained]);
    *total += retained;
    Ok(read != 0)
}

fn read_pipe(pipe: &mut (impl Read + AsRawHandle), buffer: &mut [u8]) -> Result<usize, RunError> {
    let mut available = 0;
    // SAFETY: this is a live pipe with one reader. Only the available-byte count is requested.
    if let Err(error) = unsafe {
        PeekNamedPipe(
            HANDLE(pipe.as_raw_handle()),
            None,
            0,
            None,
            Some(&mut available),
            None,
        )
    } {
        if error.code() == ERROR_BROKEN_PIPE.to_hresult() {
            return Ok(0);
        }
        return Err(failure("inspect process output", io::Error::other(error)));
    }
    if available == 0 {
        return Ok(0);
    }
    let count = (available as usize).min(buffer.len());
    pipe.read(&mut buffer[..count])
        .map_err(|error| failure("read process output", error))
}

/// Decodes the UTF-8/UTF-16 text conventions used by WSL and Windows command diagnostics.
pub fn decode_windows_text(bytes: &[u8]) -> String {
    let bom = bytes.strip_prefix(&[0xFF, 0xFE]);
    let bytes = bom.unwrap_or(bytes);
    if bom.is_some()
        || bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).any(|byte| *byte == 0)
    {
        String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

pub fn output(cmd: &mut Command, secs: u64) -> Result<String, String> {
    let captured = capture(cmd, Duration::from_secs(secs), None, MAX_OUTPUT)
        .map_err(|error| error.to_string())?;
    if captured.status.success() {
        return Ok(captured.stdout);
    }
    let msg = if captured.stderr.trim().is_empty() {
        &captured.stdout
    } else {
        &captured.stderr
    };
    let last = msg
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.chars().all(|c| "-\\|/ ".contains(c)))
        .unwrap_or("");
    Err(if last.is_empty() {
        format!(
            "It failed (exit code {}).",
            captured.status.code().unwrap_or(-1)
        )
    } else {
        last.to_owned()
    })
}

#[cfg(test)]
mod containment_tests;

#[cfg(test)]
mod tests {
    use std::{os::windows::io::FromRawHandle, sync::Arc};

    use super::*;

    fn sleep_command() -> Command {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 30",
        ]);
        cmd
    }

    #[test]
    fn a_limited_mutation_is_stopped_at_its_deadline() {
        let started = Instant::now();
        let error = capture_mutation_within(&mut sleep_command(), 1024, Duration::from_millis(500))
            .unwrap_err();
        assert!(matches!(error, RunError::TimedOut), "{error}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn captures_both_streams_and_nonzero_status() {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/D", "/C", "(echo stdout)&(echo stderr 1>&2)&exit /B 7"]);
        let out = capture(&mut cmd, Duration::from_secs(10), None, 1024).unwrap();
        assert_eq!(out.status.code(), Some(7));
        assert!(out.stdout.contains("stdout"));
        assert!(out.stderr.contains("stderr"));
    }

    #[test]
    fn raw_capture_preserves_utf16_and_binary_bytes_on_both_streams() {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$out = [Console]::OpenStandardOutput(); \
             $out.Write([byte[]]@(255,254,233,0,73,108,0,0),0,8); \
             $err = [Console]::OpenStandardError(); \
             $err.Write([byte[]]@(0,128,255,1,254),0,5); exit 7",
        ]);
        let output = capture_bytes(&mut cmd, Duration::from_secs(10), None, 1024).unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, [255, 254, 233, 0, 73, 108, 0, 0]);
        assert_eq!(output.stderr, [0, 128, 255, 1, 254]);
    }

    #[test]
    fn timeout_and_cancellation_stop_running_commands() {
        let started = Instant::now();
        assert!(matches!(
            capture(
                &mut Command::new("must-not-be-started"),
                Duration::ZERO,
                None,
                1024
            ),
            Err(RunError::TimedOut)
        ));
        assert!(matches!(
            capture(&mut sleep_command(), Duration::from_millis(100), None, 1024),
            Err(RunError::TimedOut)
        ));
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let setter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Relaxed);
        });
        assert!(matches!(
            capture(
                &mut sleep_command(),
                Duration::from_secs(10),
                Some(&cancel),
                1024
            ),
            Err(RunError::Cancelled)
        ));
        setter.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn refuses_excess_output_instead_of_truncating_success() {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/D", "/C", "for /L %i in (1,1,10000) do @echo output"]);
        assert!(matches!(
            capture(&mut cmd, Duration::from_secs(10), None, 1024),
            Err(RunError::OutputLimit { limit: 1024 })
        ));
    }

    #[test]
    fn inherited_pipe_does_not_hang_and_descendant_is_stopped() {
        use windows::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile", "-NonInteractive", "-Command",
            "$p = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 30' -NoNewWindow -PassThru; Write-Output $p.Id",
        ]);
        let started = Instant::now();
        // The bound stays below the grandchild's 30 s sleep, so success proves we did not wait for it.
        let output = capture(&mut cmd, Duration::from_secs(25), None, 1024).unwrap();
        assert!(output.status.success(), "{}", output.stderr);
        let pid: u32 = output.stdout.trim().parse().unwrap();
        // SAFETY: this only opens a synchronization handle for the child started by this test.
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            // SAFETY: this successful OpenProcess handle now has one RAII owner.
            let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
            // SAFETY: the owned handle is valid and the wait is bounded.
            let status = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 2000) };
            assert_eq!(status, WAIT_OBJECT_0);
        }
        assert!(started.elapsed() < Duration::from_secs(25));
    }
}
