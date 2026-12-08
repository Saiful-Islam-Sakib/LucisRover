use std::{
    ffi::OsStr,
    io,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::NonNull,
    rc::Rc,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{
            ERROR_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::Credentials::{
            CRED_FLAGS, CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
        },
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    core::{PCWSTR, PWSTR},
};

struct Credential(NonNull<CREDENTIALW>);

impl Drop for Credential {
    fn drop(&mut self) {
        // SAFETY: successful CredReadW transferred this exact allocation to the guard.
        unsafe { CredFree(self.0.as_ptr().cast()) };
    }
}

pub fn read(target: &OsStr) -> io::Result<Option<Vec<u8>>> {
    let target = crate::wstr::wide_checked(target)?;
    let mut credential = std::ptr::null_mut();
    // SAFETY: target has retained, terminated storage and credential is a valid output.
    if let Err(error) = unsafe {
        CredReadW(
            PCWSTR(target.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            &mut credential,
        )
    } {
        return missing_or_error(error);
    }
    let credential = Credential(NonNull::new(credential).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "The credential result is missing.",
        )
    })?);
    // SAFETY: the guard retains the CREDENTIALW allocation returned by the successful query.
    let value = unsafe { credential.0.as_ref() };
    let Some((bytes, length)) = blob_range(value)? else {
        return Ok(Some(Vec::new()));
    };
    // SAFETY: CredReadW guarantees length initialized bytes inside its retained allocation.
    Ok(Some(
        unsafe { std::slice::from_raw_parts(bytes.as_ptr(), length) }.to_vec(),
    ))
}

fn blob_range(value: &CREDENTIALW) -> io::Result<Option<(NonNull<u8>, usize)>> {
    let length = value.CredentialBlobSize as usize;
    if value.Type != CRED_TYPE_GENERIC || length > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The credential result has an invalid type or size.",
        ));
    }
    if length == 0 {
        return Ok(None);
    }
    let bytes = NonNull::new(value.CredentialBlob).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "The credential blob is missing.",
        )
    })?;
    Ok(Some((bytes, length)))
}

fn missing_or_error(error: windows::core::Error) -> io::Result<Option<Vec<u8>>> {
    if error.code() == ERROR_NOT_FOUND.to_hresult() {
        Ok(None)
    } else {
        Err(crate::error::io_error(error))
    }
}

pub fn write(target: &OsStr, secret: &[u8]) -> io::Result<()> {
    let mut target = crate::wstr::wide_checked(target)?;
    if secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The credential exceeds Windows' blob limit.",
        ));
    }
    let mut user = crate::wstr::wide("LucisRover");
    let mut blob = secret.to_vec();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: all inputs have retained storage throughout this synchronous copy operation.
    unsafe { CredWriteW(&credential, 0) }.map_err(crate::error::io_error)
}

/// Serializes this application's credential initialization across processes/logon sessions.
pub struct StoreLock {
    handle: OwnedHandle,
    _thread: PhantomData<Rc<()>>,
}

impl StoreLock {
    pub fn acquire(timeout: Duration) -> io::Result<Self> {
        let sid = crate::identity::current_user_sid()?;
        Self::named(&format!(r"Global\LucisRoverCredentials-{sid}"), timeout)
    }

    fn named(name: &str, timeout: Duration) -> io::Result<Self> {
        let name = crate::wstr::wide_checked(name)?;
        // SAFETY: name has retained, terminated storage; security uses the token's default DACL.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
            .map_err(crate::error::io_error)?;
        if handle.is_invalid() {
            return Err(io::Error::other("The credential lock handle is invalid."));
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
                "Another application instance is preparing cloud credentials. Try again after it finishes.",
            )),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("Unexpected credential lock wait result.")),
        }
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        // SAFETY: this non-Send guard owns one successful mutex acquisition on this thread.
        if let Err(error) = unsafe { ReleaseMutex(HANDLE(self.handle.as_raw_handle())) } {
            eprintln!("Couldn't release the credential store lock: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, sync::mpsc, thread};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_SUCH_LOGON_SESSION};

    #[test]
    fn only_a_genuinely_missing_credential_is_absent_and_invalid_targets_never_dispatch() {
        assert!(missing_or_error(ERROR_NOT_FOUND.into()).unwrap().is_none());
        assert_eq!(
            missing_or_error(ERROR_ACCESS_DENIED.into())
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(missing_or_error(ERROR_NO_SUCH_LOGON_SESSION.into()).is_err());
        assert_eq!(
            read(OsStr::new("owned\0alias")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            write(OsStr::new("owned\0alias"), b"fixture")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            write(
                OsStr::new("owned"),
                &vec![0; CRED_MAX_CREDENTIAL_BLOB_SIZE as usize + 1]
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn malformed_native_blob_ranges_are_rejected_before_dereferencing() {
        let mut value = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            ..Default::default()
        };
        assert!(blob_range(&value).unwrap().is_none());
        value.CredentialBlobSize = 1;
        assert_eq!(
            blob_range(&value).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut byte = 0xff;
        value.CredentialBlob = &mut byte;
        assert_eq!(blob_range(&value).unwrap().unwrap().1, 1);
        value.CredentialBlobSize = CRED_MAX_CREDENTIAL_BLOB_SIZE + 1;
        assert!(blob_range(&value).is_err());
        value.CredentialBlobSize = 1;
        value.Type = Default::default();
        assert!(blob_range(&value).is_err());
    }

    #[test]
    fn owned_store_lock_child() {
        let Ok(name) = std::env::var("LUCIS_ROVER_CREDENTIAL_LOCK_FIXTURE") else {
            return;
        };
        assert!(name.starts_with(r"Global\LucisRoverCredentialFixture-"));
        assert_eq!(
            StoreLock::named(&name, Duration::from_millis(20))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn an_exclusive_named_fixture_serializes_processes_and_releases_after_drop() {
        let name = format!(
            r"Global\LucisRoverCredentialFixture-{}-{:032x}",
            crate::identity::current_user_sid().unwrap(),
            windows::core::GUID::new().unwrap().to_u128()
        );
        let first = StoreLock::named(&name, Duration::ZERO).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "credentials::tests::owned_store_lock_child",
                "--nocapture",
            ])
            .env("LUCIS_ROVER_CREDENTIAL_LOCK_FIXTURE", &name);
        let output =
            crate::process::capture(&mut child, Duration::from_secs(10), None, 8 * 1024).unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            output.stdout,
            output.stderr
        );
        let (ready, waiting) = mpsc::channel();
        let worker = thread::spawn(move || {
            ready.send(()).unwrap();
            let _guard = StoreLock::named(&name, Duration::from_secs(2)).unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(first);
        worker.join().unwrap();
    }
}
