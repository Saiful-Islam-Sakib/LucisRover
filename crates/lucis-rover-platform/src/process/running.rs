use std::process::{ChildStderr, ChildStdout};

use super::*;

struct Tail {
    bytes: Vec<u8>,
    limit: usize,
    truncated: bool,
}

impl Tail {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            truncated: false,
        }
    }

    fn append(&mut self, bytes: &[u8]) {
        let discard = self
            .bytes
            .len()
            .saturating_add(bytes.len())
            .saturating_sub(self.limit);
        self.truncated |= discard > 0;
        if bytes.len() >= self.limit {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&bytes[bytes.len() - self.limit..]);
        } else {
            self.bytes.drain(..discard);
            self.bytes.extend_from_slice(bytes);
        }
    }
}

/// A contained background process owned and polled by a worker, not by the render thread.
/// Dropping is emergency termination/actual-exit cleanup, not application-specific flushing.
/// Missing Windows lifetime observations report unconfirmed completion instead of success.
pub struct RunningProcess {
    process: ContainedChild,
    stdout: ChildStdout,
    stderr: ChildStderr,
    out: Tail,
    err: Tail,
    status: Option<ExitStatus>,
    finished: bool,
}

impl RunningProcess {
    /// Starts hidden/suspended, assigns the private job, then resumes the original thread.
    /// Retains at most `per_stream_limit` bytes of each stream's newest output.
    pub fn start(cmd: &mut Command, per_stream_limit: usize) -> Result<Self, RunError> {
        Self::start_using(cmd, per_stream_limit, |_, _| Ok(()))
    }

    fn start_using(
        cmd: &mut Command,
        per_stream_limit: usize,
        before_assign: impl FnOnce(&Child, &Job) -> io::Result<()>,
    ) -> Result<Self, RunError> {
        if per_stream_limit > MAX_OUTPUT {
            return Err(failure(
                "configure background-process output",
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The per-stream retained-output limit exceeds the supported bound.",
                ),
            ));
        }
        let (mut process, primary) = suspended_child(cmd, before_assign)?;
        let result = (|| {
            let missing = || {
                failure(
                    "capture process output",
                    io::Error::other("Missing output pipe"),
                )
            };
            let stdout = process.child.stdout.take().ok_or_else(missing)?;
            let stderr = process.child.stderr.take().ok_or_else(missing)?;
            startup::resume(&primary)
                .map_err(|error| failure("resume the contained background process", error))?;
            Ok((stdout, stderr))
        })();
        let (stdout, stderr) = match result {
            Ok(pipes) => pipes,
            Err(error) => return process.complete(Err(error)),
        };
        Ok(Self {
            process,
            stdout,
            stderr,
            out: Tail::new(per_stream_limit),
            err: Tail::new(per_stream_limit),
            status: None,
            finished: false,
        })
    }

    pub fn id(&self) -> u32 {
        self.process.child.id()
    }

    pub fn primary_status(&self) -> Option<ExitStatus> {
        self.status
    }

    pub fn recent_stdout(&self) -> &[u8] {
        &self.out.bytes
    }

    pub fn recent_stderr(&self) -> &[u8] {
        &self.err.bytes
    }

    pub fn output_truncated(&self) -> bool {
        self.out.truncated || self.err.truncated
    }

    /// Performs one bounded drain of each pipe. Completion includes all contained descendants
    /// and final output, even if the primary process exited earlier.
    pub fn poll(&mut self) -> Result<Option<ExitStatus>, RunError> {
        if self.finished {
            return Ok(self.status);
        }
        if self.status.is_none() {
            self.status = self
                .process
                .child
                .try_wait()
                .map_err(|error| failure("check the background process", error))?;
        }
        let tree_finished = self
            .process
            .job
            .poll_completion()
            .map_err(|error| failure("check delegated background-process completion", error))?;
        let exited = self.status.is_some() && tree_finished;
        let mut buffer = [0; 16 * 1024];
        let read_out = read_pipe(&mut self.stdout, &mut buffer)?;
        self.out.append(&buffer[..read_out]);
        let read_err = read_pipe(&mut self.stderr, &mut buffer)?;
        self.err.append(&buffer[..read_err]);
        if exited && read_out == 0 && read_err == 0 {
            self.finished = true;
            self.process.cleaned = true;
            Ok(self.status)
        } else {
            Ok(None)
        }
    }

    /// Lets the process outlive this owner: it leaves the kill-on-close guarantee and its output
    /// pipes close. Returns a handle to the original process, for its identity and later stop.
    /// Only a single-process tool may be released; descendants are no longer tracked.
    pub fn release(mut self) -> Result<OwnedProcess, RunError> {
        let process = OwnedProcess::duplicate(self.process.child.as_raw_handle(), self.id())
            .map_err(|error| failure("retain the released background process", error))?;
        self.process
            .job
            .release()
            .map_err(|error| failure("release the background process", error))?;
        self.process.cleaned = true;
        Ok(process)
    }

    /// Explicitly terminates the private tree and waits for actual exit/final output.
    /// Call only after any required application-specific graceful shutdown/flush checks.
    pub fn terminate_and_wait(&mut self) -> Result<ExitStatus, RunError> {
        self.process
            .stop()
            .map_err(|error| failure("stop the background process", error))?;
        loop {
            if let Some(status) = self.poll()? {
                return Ok(status);
            }
        }
    }
}

#[cfg(test)]
mod tests;
