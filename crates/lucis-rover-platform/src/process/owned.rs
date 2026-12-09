use std::{
    ffi::OsStr,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    path::Path,
    process::Child,
};
use windows::{
    Win32::{
        Foundation::{
            DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        System::Threading::{
            GetCurrentProcess, GetExitCodeProcess, GetProcessId, INFINITE, TerminateProcess,
            WaitForSingleObject,
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL},
        },
    },
    core::{PCWSTR, w},
};

pub struct OwnedProcess(OwnedHandle);

impl OwnedProcess {
    pub fn from_child(child: Child) -> Self {
        Self(child.into())
    }

    /// Copies an original process handle, not a PID reopened after a possible reuse.
    /// Keep its original owner alive throughout this call.
    pub fn duplicate(original: RawHandle, expected_process: u32) -> io::Result<Self> {
        if original.is_null() || expected_process == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A retained process handle and nonzero process ID are required.",
            ));
        }
        let mut handle = HANDLE::default();
        // SAFETY: opaque handles are validated by Windows; the output is writable.
        // The caller retains the original owner and no handle is transferred or closed here.
        unsafe {
            let current = GetCurrentProcess();
            DuplicateHandle(
                current,
                HANDLE(original),
                current,
                &mut handle,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(crate::error::io_error)?;
        // SAFETY: successful DuplicateHandle returned a new handle with one owner.
        let process = Self(unsafe { OwnedHandle::from_raw_handle(handle.0) });
        if process.id()? != expected_process {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The original process handle has a different process ID.",
            ));
        }
        Ok(process)
    }

    pub fn poll(&self) -> io::Result<Option<u32>> {
        if self.is_running()? {
            Ok(None)
        } else {
            self.wait().map(Some)
        }
    }

    /// Requests termination of this actual process object; poll/wait still confirms exit.
    pub fn terminate(&self) -> io::Result<()> {
        if !self.is_running()? {
            return Ok(());
        }
        // SAFETY: this retained process handle cannot be closed or replaced during the call.
        unsafe { TerminateProcess(HANDLE(self.0.as_raw_handle()), 1) }
            .map_err(crate::error::io_error)
    }

    pub fn elevated(executable: &Path, parameters: &OsStr) -> io::Result<Self> {
        Self::elevated_with_show(executable, parameters, SW_HIDE.0)
    }

    /// Preserves interactive installer windows while retaining the returned process.
    pub fn elevated_visible(executable: &Path, parameters: &OsStr) -> io::Result<Self> {
        Self::elevated_with_show(executable, parameters, SW_SHOWNORMAL.0)
    }

    fn elevated_with_show(executable: &Path, parameters: &OsStr, show: i32) -> io::Result<Self> {
        let executable = crate::wstr::wide_path_checked(executable)?;
        let parameters = crate::wstr::wide_checked(parameters)?;
        let _apartment = crate::com::Apartment::sta()?;
        let mut launch = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(executable.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            nShow: show,
            ..Default::default()
        };
        // SAFETY: every input pointer has terminated, retained storage; COM is initialized
        // on this thread. The successful process handle is transferred to one owner.
        unsafe { ShellExecuteExW(&mut launch) }.map_err(crate::error::io_error)?;
        if launch.hProcess.is_invalid() {
            return Err(io::Error::other(
                "The elevated launch did not return an owned process handle.",
            ));
        }
        // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers this valid process handle to the caller.
        Ok(Self(unsafe {
            OwnedHandle::from_raw_handle(launch.hProcess.0)
        }))
    }

    pub fn id(&self) -> io::Result<u32> {
        // SAFETY: this is a retained process handle, not a reopened numeric PID.
        let id = unsafe { GetProcessId(HANDLE(self.0.as_raw_handle())) };
        if id == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(id)
        }
    }

    pub fn is_running(&self) -> io::Result<bool> {
        // SAFETY: this probes the retained process object without reopening its numeric PID.
        match unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("Unexpected process wait result.")),
        }
    }

    /// Blocks until the actual retained process exits; intended for an owned worker.
    pub fn wait(&self) -> io::Result<u32> {
        // SAFETY: the retained process object cannot be closed during this wait.
        let result = unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), INFINITE) };
        match result {
            WAIT_OBJECT_0 => {}
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            _ => return Err(io::Error::other("Unexpected process wait result.")),
        }
        let mut code = 0;
        // SAFETY: the signalled process remains owned and the output is valid for this query.
        unsafe { GetExitCodeProcess(HANDLE(self.0.as_raw_handle()), &mut code) }
            .map_err(crate::error::io_error)?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Command, ExitStatus, Stdio},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn visible_elevation_rejects_nul_before_native_dispatch() {
        let error =
            OwnedProcess::elevated_visible(Path::new("cmd.exe\0other"), OsStr::new("/c exit 0"))
                .err()
                .expect("an embedded path NUL must fail before any elevation");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let error =
            OwnedProcess::elevated_visible(Path::new("cmd.exe"), OsStr::new("/c exit\0other"))
                .err()
                .expect("an embedded argument NUL must fail before any elevation");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn waits_on_the_owned_process_and_retains_its_nonzero_exit() {
        let child = Command::new("cmd.exe")
            .args(["/d", "/c", "exit", "7"])
            .creation_flags(crate::process::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let id = child.id();
        let process = OwnedProcess::from_child(child);
        assert_eq!(process.id().unwrap(), id);
        assert_eq!(process.wait().unwrap(), 7);
        assert!(!process.is_running().unwrap());
        assert_eq!(process.wait().unwrap(), 7);
    }

    struct OwnedChild(Child);

    impl OwnedChild {
        fn wait(&mut self) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    return status;
                }
                assert!(Instant::now() < deadline, "Owned CMD did not exit.");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            match self.0.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {}
                Err(error) => eprintln!("Owned CMD cleanup poll failed: {error}"),
            }
            if let Err(error) = self.0.kill() {
                eprintln!("Owned CMD cleanup termination failed: {error}");
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match self.0.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Ok(None) => {
                        eprintln!("Owned CMD cleanup did not observe actual exit.");
                        return;
                    }
                    Err(error) => {
                        eprintln!("Owned CMD cleanup wait failed: {error}");
                        return;
                    }
                }
            }
        }
    }

    fn owned_child(command: &str) -> OwnedChild {
        OwnedChild(
            Command::new("cmd.exe")
                .args(["/d", "/c", command])
                .creation_flags(crate::process::CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    #[test]
    fn duplicated_original_handle_reports_signalled_exit_259_as_finished() {
        let mut child = owned_child("exit /b 259");
        let process = OwnedProcess::duplicate(child.0.as_raw_handle(), child.0.id()).unwrap();
        assert_eq!(child.wait().code(), Some(259));
        assert_eq!(process.poll().unwrap(), Some(259));
        drop(child);
        assert_eq!(process.poll().unwrap(), Some(259));
    }

    #[test]
    fn mismatched_process_identity_fails_without_stopping_the_original() {
        let mut child = owned_child("set /p owned_guard=");
        let error = OwnedProcess::duplicate(child.0.as_raw_handle(), u32::MAX)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(child.0.try_wait().unwrap().is_none());
        assert!(OwnedProcess::duplicate(std::ptr::null_mut(), child.0.id()).is_err());
    }

    #[test]
    fn explicit_termination_requires_actual_original_process_exit() {
        let mut child = owned_child("set /p owned_guard=");
        let process = OwnedProcess::duplicate(child.0.as_raw_handle(), child.0.id()).unwrap();
        assert_eq!(process.poll().unwrap(), None);
        process.terminate().unwrap();
        assert_eq!(child.wait().code(), Some(1));
        assert_eq!(process.wait().unwrap(), 1);
        assert_eq!(process.poll().unwrap(), Some(1));
    }
}
