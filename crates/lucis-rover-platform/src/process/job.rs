use std::{
    io,
    os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
    thread,
    time::Duration,
};

use windows::Win32::{
    Foundation::{
        ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0,
        WAIT_TIMEOUT, WIN32_ERROR,
    },
    System::{
        IO::{CreateIoCompletionPort, GetQueuedCompletionStatus},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectAssociateCompletionPortInformation, JobObjectBasicAccountingInformation,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        SystemServices::JOB_OBJECT_MSG_NEW_PROCESS,
        Threading::{
            INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
};

const MAX_TRACKED: usize = 4096;
const NOTIFICATIONS_PER_POLL: usize = 64;

pub(super) struct Job {
    handle: OwnedHandle,
    port: OwnedHandle,
    primary: Option<u32>,
    observed: u64,
    pending: Vec<OwnedHandle>,
    tracking_error: Option<String>,
}

impl Job {
    pub(super) fn new() -> io::Result<Self> {
        // SAFETY: no name/security pointer is supplied; success returns an owned job handle.
        let handle = unsafe { CreateJobObjectW(None, None) }.map_err(crate::error::io_error)?;
        // SAFETY: the successful job handle is valid and has one owner.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        // SAFETY: INVALID_HANDLE_VALUE creates a new, private port without associating a file.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1) }
            .map_err(crate::error::io_error)?;
        // SAFETY: successful creation transferred this valid port handle to us.
        let port = unsafe { OwnedHandle::from_raw_handle(port.0) };
        let job = Self {
            handle,
            port,
            primary: None,
            observed: 0,
            pending: Vec::new(),
            tracking_error: None,
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the owned job and initialized native layout remain valid for this call.
        unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        }
        .map_err(crate::error::io_error)?;
        let port_info = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: std::ptr::null_mut(),
            CompletionPort: HANDLE(job.port.as_raw_handle()),
        };
        // SAFETY: association happens before any child joins; both handles remain retained.
        unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectAssociateCompletionPortInformation,
                (&raw const port_info).cast(),
                size_of_val(&port_info) as u32,
            )
        }
        .map_err(crate::error::io_error)?;
        Ok(job)
    }

    /// Drops the kill-on-close limit, so members outlive this job's last handle.
    pub(super) fn release(&self) -> io::Result<()> {
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: the owned job and initialized native layout remain valid for this call.
        unsafe {
            SetInformationJobObject(
                self.handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        }
        .map_err(crate::error::io_error)
    }

    pub(super) fn handle(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are retained for this synchronous assignment.
        unsafe { AssignProcessToJobObject(self.handle(), HANDLE(child.as_raw_handle())) }
            .map_err(crate::error::io_error)
    }

    pub(super) fn track_primary(&mut self, child: &Child) -> io::Result<()> {
        let handle = child.as_handle().try_clone_to_owned()?;
        self.pending.push(handle);
        self.primary = Some(child.id());
        self.observed += 1;
        Ok(())
    }

    fn accounting(&self) -> io::Result<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: this private job and correctly sized output remain valid for the query.
        unsafe {
            QueryInformationJobObject(
                Some(self.handle()),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                None,
            )
        }
        .map_err(crate::error::io_error)?;
        Ok(info)
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> io::Result<bool> {
        Ok(self.accounting()?.ActiveProcesses == 0)
    }

    fn notifications(&mut self) -> io::Result<bool> {
        for _ in 0..NOTIFICATIONS_PER_POLL {
            let (mut message, mut key) = (0, 0);
            let mut value = std::ptr::null_mut();
            // SAFETY: this is a private job-notification port. Returned value is a PID token,
            // never dereferenced as OVERLAPPED storage; all outputs live throughout the call.
            if let Err(error) = unsafe {
                GetQueuedCompletionStatus(
                    HANDLE(self.port.as_raw_handle()),
                    &mut message,
                    &mut key,
                    &mut value,
                    0,
                )
            } {
                if error.code() == WIN32_ERROR(WAIT_TIMEOUT.0).to_hresult() {
                    return Ok(true);
                }
                return Err(crate::error::io_error(error));
            }
            if key != 0 {
                return Err(io::Error::other("Unexpected private job-notification key."));
            }
            if message == JOB_OBJECT_MSG_NEW_PROCESS
                && let Err(error) = self.track_member(value.addr())
                && self.tracking_error.is_none()
            {
                self.tracking_error = Some(error.to_string());
            }
        }
        Ok(false)
    }

    fn track_member(&mut self, pid: usize) -> io::Result<()> {
        let pid = u32::try_from(pid)
            .ok()
            .filter(|pid| *pid != 0)
            .ok_or_else(|| io::Error::other("Invalid contained-process notification."))?;
        if self.primary == Some(pid) {
            return Ok(());
        }
        self.observed += 1;
        if self.pending.len() >= MAX_TRACKED {
            return Err(io::Error::other(
                "The contained-process tracking budget was exceeded; completion is unconfirmed.",
            ));
        }
        // SAFETY: only synchronization/query rights are requested for a job-reported PID.
        // Membership or completed exit is checked before retaining it; it is never killed by PID.
        let handle = match unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        } {
            Ok(handle) => handle,
            Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Ok(()),
            Err(error) => return Err(crate::error::io_error(error)),
        };
        // SAFETY: the successful process handle has exactly one RAII owner.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        if signaled(&handle, 0)? {
            return Ok(());
        }
        let mut inside = Default::default();
        // SAFETY: both retained handles and the boolean output remain valid for this query.
        unsafe {
            IsProcessInJob(
                HANDLE(handle.as_raw_handle()),
                Some(self.handle()),
                &mut inside,
            )
        }
        .map_err(crate::error::io_error)?;
        if !inside.as_bool() {
            return Err(io::Error::other(
                "A notified process could not be verified in its private job; completion is unconfirmed.",
            ));
        }
        self.pending.push(handle);
        Ok(())
    }

    fn reap(&mut self) -> io::Result<()> {
        let mut index = 0;
        while index < self.pending.len() {
            if signaled(&self.pending[index], 0)? {
                self.pending.swap_remove(index);
            } else {
                index += 1;
            }
        }
        Ok(())
    }

    pub(super) fn poll_completion(&mut self) -> io::Result<bool> {
        let drained = self.notifications()?;
        self.reap()?;
        let info = self.accounting()?;
        if info.ActiveProcesses != 0 || !drained || !self.pending.is_empty() {
            return Ok(false);
        }
        if let Some(error) = &self.tracking_error {
            return Err(io::Error::other(error.clone()));
        }
        // Notifications are best effort; never turn a missing observation into success.
        if self.observed != u64::from(info.TotalProcesses) {
            return Err(io::Error::other(
                "Not every contained process could be acknowledged; completion is unconfirmed.",
            ));
        }
        Ok(true)
    }

    pub(super) fn stop(&mut self, child: &mut Child) -> io::Result<()> {
        let observation = self.notifications();
        // SAFETY: this unnamed, non-inheritable private job contains only our command tree.
        unsafe { TerminateJobObject(self.handle(), 1) }.map_err(crate::error::io_error)?;
        child.wait()?;
        observation?;
        loop {
            self.notifications()?;
            for handle in &self.pending {
                signaled(handle, INFINITE)?;
            }
            if self.poll_completion()? {
                return Ok(());
            }
            // SAFETY: repeat termination only on the same retained private job, never a PID.
            unsafe { TerminateJobObject(self.handle(), 1) }.map_err(crate::error::io_error)?;
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn signaled(handle: &OwnedHandle, millis: u32) -> io::Result<bool> {
    // SAFETY: this retained process handle cannot be closed during the bounded/infinite wait.
    match unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), millis) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        WAIT_FAILED => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(
            "Unexpected contained-process wait result.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{startup, suspended_child};
    use std::{process::Command, time::Instant};

    #[test]
    fn missing_descendant_notification_cannot_acknowledge_an_empty_job() {
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C", "cmd.exe /D /C exit 0"]);
        let (mut process, primary) = suspended_child(&mut command, |_, _| Ok(())).unwrap();
        startup::resume(&primary).unwrap();
        assert!(process.child.wait().unwrap().success());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !process.job.is_empty().unwrap() {
            assert!(
                Instant::now() < deadline,
                "Owned CMD descendants did not settle."
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert!(process.job.accounting().unwrap().TotalProcesses > 1);
        loop {
            let (mut message, mut key) = (0, 0);
            let mut value = std::ptr::null_mut();
            // SAFETY: discard only this test's private job notifications to inject documented
            // best-effort delivery loss; no returned PID token is dereferenced.
            if let Err(error) = unsafe {
                GetQueuedCompletionStatus(
                    HANDLE(process.job.port.as_raw_handle()),
                    &mut message,
                    &mut key,
                    &mut value,
                    0,
                )
            } {
                assert_eq!(error.code(), WIN32_ERROR(WAIT_TIMEOUT.0).to_hresult());
                break;
            }
        }
        assert!(process.job.is_empty().unwrap());
        let error = process.job.poll_completion().unwrap_err().to_string();
        assert!(error.contains("completion is unconfirmed"), "{error}");
    }
}
