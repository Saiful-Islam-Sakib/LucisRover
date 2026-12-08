use std::{
    io,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    core::PCWSTR,
};

/// One thread's acquisition of a named Windows mutex, including an abandoned acquisition.
pub struct NamedMutex {
    handle: OwnedHandle,
    _thread: PhantomData<Rc<()>>,
}

impl NamedMutex {
    pub fn acquire(name: &str, timeout: Duration) -> io::Result<Self> {
        let name = crate::wstr::wide_checked(name)?;
        // SAFETY: name has retained, terminated storage; security uses the token's default DACL.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
            .map_err(crate::error::io_error)?;
        if handle.is_invalid() {
            return Err(io::Error::other("The mutex handle is invalid."));
        }
        // SAFETY: successful CreateMutexW transferred this handle, initially without ownership.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let millis = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: this owned mutex handle remains valid throughout the finite wait.
        match unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), millis) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self {
                handle,
                _thread: PhantomData,
            }),
            WAIT_TIMEOUT => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Another application instance is using this resource. Try again after it finishes.",
            )),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("Unexpected mutex wait result.")),
        }
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        // SAFETY: this non-Send guard owns one successful mutex acquisition on this thread.
        if let Err(error) = unsafe { ReleaseMutex(HANDLE(self.handle.as_raw_handle())) } {
            eprintln!("Couldn't release the named mutex: {error}");
        }
    }
}
