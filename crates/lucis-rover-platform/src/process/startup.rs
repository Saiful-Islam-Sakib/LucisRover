use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
};
use windows::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, HANDLE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        Threading::{
            GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
            THREAD_SUSPEND_RESUME,
        },
    },
};

pub(super) fn primary_thread(child: &mut Child) -> io::Result<OwnedHandle> {
    // std::Child closes its primary-thread handle; only the suspended child's sole
    // thread may be reopened, before allowing any command code to execute.
    // SAFETY: this creates an owned read-only thread snapshot without following pointers.
    let snapshot =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }.map_err(io::Error::other)?;
    // SAFETY: the successful snapshot handle has exactly one RAII owner.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let mut entry = THREADENTRY32 {
        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: the live snapshot and correctly sized output remain valid for the call.
    unsafe { Thread32First(HANDLE(snapshot.as_raw_handle()), &mut entry) }
        .map_err(io::Error::other)?;
    let mut thread = None;
    loop {
        if entry.th32OwnerProcessID == child.id() && thread.replace(entry.th32ThreadID).is_some() {
            return Err(io::Error::other(
                "The suspended background process has more than one thread; none was resumed.",
            ));
        }
        // SAFETY: the snapshot remains owned and entry is its live, initialized output.
        match unsafe { Thread32Next(HANDLE(snapshot.as_raw_handle()), &mut entry) } {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(error) => return Err(io::Error::other(error)),
        }
    }
    let id = thread.ok_or_else(|| {
        io::Error::other("The suspended background process has no primary thread to resume.")
    })?;
    // SAFETY: only the sole thread reported for this owned child's PID is opened.
    // The returned object is retained and validated before it can ever be resumed.
    let thread = unsafe {
        OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
            false,
            id,
        )
    }
    .map_err(io::Error::other)?;
    // SAFETY: OpenThread returned a valid handle with one owner.
    let thread = unsafe { OwnedHandle::from_raw_handle(thread.0) };
    // SAFETY: the owned thread handle remains valid throughout the synchronous query.
    let owner = unsafe { GetProcessIdOfThread(HANDLE(thread.as_raw_handle())) };
    if owner == 0 {
        return Err(io::Error::last_os_error());
    }
    if owner != child.id() || child.try_wait()?.is_some() {
        return Err(io::Error::other(
            "The original suspended process/thread is no longer available; nothing was resumed.",
        ));
    }
    Ok(thread)
}

pub(super) fn resume(thread: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the caller holds the sole original thread, validated against its still-live
    // owned child after required ownership setup. Retaining it prevents thread-ID reuse.
    let suspended = unsafe { ResumeThread(HANDLE(thread.as_raw_handle())) };
    match suspended {
        1 => Ok(()),
        u32::MAX => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(
            "The background thread had an unexpected suspension state.",
        )),
    }
}
