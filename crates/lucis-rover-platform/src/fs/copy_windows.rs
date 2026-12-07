use super::{
    FileReference,
    copy::{CopyError, CopyReceipt, CopyResult},
};
use crate::{error::io_error, wstr::wide_path_checked};
use lucis_rover_core::{path::os_path, tasks::panic_message};
use std::{
    any::Any,
    ffi::c_void,
    fs::File,
    io,
    mem::ManuallyDrop,
    os::windows::io::FromRawHandle,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            COPY_FILE_ALLOW_DECRYPTED_DESTINATION, COPY_FILE_FAIL_IF_EXISTS,
            COPY_FILE_NO_BUFFERING, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
    },
    core::PCWSTR,
};

struct Context<'a> {
    progress: &'a mut dyn FnMut(u64) -> bool,
    source: Option<FileReference>,
    destination: Option<FileReference>,
    bytes: Option<u64>,
    error: Option<io::Error>,
    panic: Option<Box<dyn Any + Send>>,
}

unsafe fn reference(handle: HANDLE, source: bool) -> io::Result<FileReference> {
    // SAFETY: the caller supplies a live borrowed native file handle; ManuallyDrop never closes it.
    let borrowed = ManuallyDrop::new(unsafe { File::from_raw_handle(handle.0) });
    if source {
        FileReference::from_file_guarded_read(&borrowed)
    } else {
        FileReference::from_file(&borrowed)
    }
}

unsafe extern "system" fn routine(
    _total: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    stream: u32,
    _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    source: HANDLE,
    destination: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // SAFETY: CopyFileExW synchronously uses the live, exclusively borrowed context.
    let context = unsafe { &mut *(data as *mut Context) };
    if context.panic.is_some() || context.error.is_some() {
        return PROGRESS_CANCEL;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> io::Result<_> {
        if stream == 1 {
            if context.source.is_none() {
                // SAFETY: the native callback supplies a live source handle for this stream.
                let source = unsafe { reference(source, true) }?;
                context.bytes = Some(source.metadata()?.len());
                context.source = Some(source);
            }
            if context.destination.is_none() {
                // SAFETY: the native callback supplies a live destination handle for this stream.
                context.destination = Some(unsafe { reference(destination, false) }?);
            }
        }
        Ok(if (context.progress)(transferred as u64) {
            PROGRESS_CONTINUE
        } else {
            PROGRESS_CANCEL
        })
    }));
    match result {
        Ok(Ok(choice)) => choice,
        Ok(Err(error)) => {
            context.error = Some(error);
            PROGRESS_CANCEL
        }
        Err(payload) => {
            // Retain the payload until native cancellation returns; its Drop may panic.
            context.panic = Some(payload);
            PROGRESS_CANCEL
        }
    }
}

pub fn copy_file(
    source: &Path,
    destination: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> CopyResult {
    let source_path = wide_path_checked(source).map_err(CopyError::before_copy)?;
    let destination_path = wide_path_checked(destination).map_err(CopyError::before_copy)?;
    let size = std::fs::metadata(os_path(source))
        .map_err(CopyError::before_copy)?
        .len();
    let mut flags = COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_ALLOW_DECRYPTED_DESTINATION;
    if size >= 256 << 20 {
        flags |= COPY_FILE_NO_BUFFERING;
    }
    let mut context = Context {
        progress,
        source: None,
        destination: None,
        bytes: None,
        error: None,
        panic: None,
    };
    // SAFETY: terminated paths and context remain live until synchronous native copying ends.
    let result = unsafe {
        CopyFileExW(
            PCWSTR(source_path.as_ptr()),
            PCWSTR(destination_path.as_ptr()),
            Some(routine),
            Some(&mut context as *mut _ as *const c_void),
            None,
            flags,
        )
    }
    .map_err(io_error);
    let error = if let Some(payload) = context.panic.take() {
        Some(io::Error::other(format!(
            "Copy progress callback panicked: {}",
            panic_message(payload)
        )))
    } else if context.error.is_some() {
        context.error.take()
    } else {
        result.err()
    };
    if let Some(error) = error {
        return Err(CopyError {
            uncertain: context.destination.is_none()
                && error.kind() != io::ErrorKind::AlreadyExists,
            error,
            destination: context.destination,
        });
    }
    match (context.source, context.destination, context.bytes) {
        (Some(source), Some(destination), Some(bytes)) => Ok(CopyReceipt {
            bytes,
            source,
            destination,
        }),
        (_, destination, _) => Err(CopyError {
            error: io::Error::other(
                "native copy didn't identify its source and destination objects",
            ),
            uncertain: destination.is_none(),
            destination,
        }),
    }
}
