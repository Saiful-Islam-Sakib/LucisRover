use std::{
    ffi::OsStr,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    process::Child,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{GetExitCodeProcess, GetProcessId, INFINITE, WaitForSingleObject},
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
        process::{Command, Stdio},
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
}
