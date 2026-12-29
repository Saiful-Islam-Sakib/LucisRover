use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NOT_FOUND,
        ERROR_OPERATION_ABORTED, ERROR_PIPE_CONNECTED, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
        WAIT_TIMEOUT, WIN32_ERROR,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
        WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

/// Opens an existing local pipe for reading and writing, waiting up to `wait` while its server
/// is busy with another client. `Ok(None)` when no server has created it.
pub fn open_existing(name: &OsStr, wait: Duration) -> io::Result<Option<File>> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = Instant::now() + wait;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
        {
            Ok(file) => return Ok(Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Lets the process serving `pipe` bring its window to the front. Windows allows that only to
/// the program the user just started, which may pass the right on.
pub fn allow_server_foreground(pipe: &File) -> io::Result<()> {
    let mut id = 0;
    // SAFETY: the borrowed pipe handle stays open for the call and the output is writable.
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut id) }
        .map_err(io::Error::other)?;
    // SAFETY: takes a process id by value; no pointers are involved.
    unsafe { AllowSetForegroundWindow(id) }.map_err(io::Error::other)
}

pub fn connect_client(pipe_name: &OsStr) -> Result<File, String> {
    let pipe_name = crate::wstr::wide_checked(pipe_name)
        .map_err(|error| format!("Couldn't connect to the app: {error}"))?;
    // SAFETY: the checked terminated name stays live; a successful synchronous
    // read/write handle is transferred exactly once to the returned File.
    let handle = unsafe {
        CreateFileW(
            windows::core::PCWSTR(pipe_name.as_ptr()),
            0x8000_0000 | 0x4000_0000,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't connect to the app: {e}"))?;
    // SAFETY: CreateFileW succeeded and no other owner holds this returned handle.
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

#[derive(Clone, Copy, Default)]
pub struct Control<'a> {
    pub deadline: Option<Instant>,
    pub cancel: Option<&'a AtomicBool>,
}

impl Control<'_> {
    fn check(self) -> io::Result<()> {
        if self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "The helper communication was cancelled.",
            ));
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The helper communication deadline expired.",
            ));
        }
        Ok(())
    }
}

pub struct Server {
    pipe: OwnedHandle,
    event: OwnedHandle,
}

impl Server {
    pub fn create(name: &OsStr) -> io::Result<Self> {
        let name = crate::wstr::wide_checked(name)?;
        // SAFETY: the terminated name remains alive; no borrowed security structure is used.
        // First-instance and remote rejection are mandatory for this one-client server.
        let pipe = unsafe {
            CreateNamedPipeW(
                windows::core::PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1 << 16,
                1 << 16,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful call transfers one live handle to this owner.
        let pipe = unsafe { OwnedHandle::from_raw_handle(pipe.0) };
        // SAFETY: an unnamed manual-reset event has no borrowed pointers or inherited handle.
        let event = unsafe { CreateEventW(None, true, false, None) }.map_err(io::Error::other)?;
        // SAFETY: CreateEventW returned a valid handle owned only here.
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        Ok(Self { pipe, event })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.pipe.as_raw_handle())
    }

    pub fn connect(&mut self, control: Control<'_>) -> io::Result<()> {
        control.check()?;
        let mut operation = Operation::new(self)?;
        // SAFETY: the pinned OVERLAPPED/event outlive the operation. Its guard cancels
        // and drains any pending I/O before their storage or the pipe can be released.
        let result = unsafe {
            ConnectNamedPipe(self.handle(), Some(operation.overlapped.as_mut().get_mut()))
        };
        if result
            .as_ref()
            .is_err_and(|error| error.code() == ERROR_PIPE_CONNECTED.to_hresult())
        {
            operation.pending = false;
            return Ok(());
        }
        operation.complete(result, control).map(|_| ())
    }

    /// Ends the current client's connection so the next client can connect.
    pub fn disconnect(&mut self) -> io::Result<()> {
        // SAFETY: the pipe stays owned, and every operation on it completed or was drained
        // before the borrow that started it ended.
        unsafe { DisconnectNamedPipe(self.handle()) }.map_err(io::Error::other)
    }

    pub fn client_process_id(&self) -> io::Result<u32> {
        let mut id = 0;
        // SAFETY: the pipe remains owned and the output is valid for this query.
        unsafe { GetNamedPipeClientProcessId(self.handle(), &mut id) }.map_err(io::Error::other)?;
        Ok(id)
    }

    pub fn stream<'a>(&'a mut self, control: Control<'a>) -> Stream<'a> {
        Stream {
            server: self,
            control,
        }
    }
}

pub struct Stream<'a> {
    server: &'a mut Server,
    control: Control<'a>,
}

impl Read for Stream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.control.check()?;
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut operation = Operation::new(self.server)?;
        let length = buffer.len().min(1 << 16);
        // SAFETY: the exclusive buffer and pinned OVERLAPPED remain live until complete
        // returns or its guard has cancelled and drained this exact pending operation.
        let result = unsafe {
            ReadFile(
                self.server.handle(),
                Some(&mut buffer[..length]),
                None,
                Some(operation.overlapped.as_mut().get_mut()),
            )
        };
        match operation.complete(result, self.control) {
            Ok(length) => Ok(length as usize),
            Err(error) if has_code(&error, ERROR_BROKEN_PIPE) => Ok(0),
            Err(error) => Err(error),
        }
    }
}

impl Write for Stream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.control.check()?;
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut operation = Operation::new(self.server)?;
        let length = buffer.len().min(1 << 16);
        // SAFETY: the borrowed input and pinned OVERLAPPED remain live until the exact
        // operation completes or has been cancelled and drained by its guard.
        let result = unsafe {
            WriteFile(
                self.server.handle(),
                Some(&buffer[..length]),
                None,
                Some(operation.overlapped.as_mut().get_mut()),
            )
        };
        operation
            .complete(result, self.control)
            .map(|length| length as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Every write waits for its own completion; no user-space bytes remain buffered.
        self.control.check()
    }
}

struct Operation<'a> {
    server: &'a Server,
    overlapped: Pin<Box<OVERLAPPED>>,
    pending: bool,
}

impl<'a> Operation<'a> {
    fn new(server: &'a Server) -> io::Result<Self> {
        // SAFETY: no other operation can borrow this server until the current one drains.
        unsafe { ResetEvent(HANDLE(server.event.as_raw_handle())) }.map_err(io::Error::other)?;
        Ok(Self {
            server,
            overlapped: Box::pin(OVERLAPPED {
                hEvent: HANDLE(server.event.as_raw_handle()),
                ..Default::default()
            }),
            pending: true,
        })
    }

    fn complete(
        &mut self,
        result: windows::core::Result<()>,
        control: Control<'_>,
    ) -> io::Result<u32> {
        if let Err(error) = result {
            if error.code() != ERROR_IO_PENDING.to_hresult() {
                self.pending = false;
                return Err(io::Error::other(error));
            }
            loop {
                if let Err(error) = control.check() {
                    return Err(self.cancel_error(error));
                }
                // SAFETY: the event stays owned until this exact operation has completed.
                match unsafe { WaitForSingleObject(self.overlapped.hEvent, 20) } {
                    WAIT_OBJECT_0 => break,
                    WAIT_TIMEOUT => {}
                    WAIT_FAILED => return Err(self.cancel_error(io::Error::last_os_error())),
                    _ => return Err(self.cancel_error(io::Error::other("Unexpected pipe wait."))),
                }
            }
        }
        let result = self.result(false);
        if let Err(error) = &result
            && has_code(error, ERROR_IO_INCOMPLETE)
        {
            return Err(self.cancel_error(io::Error::other(
                "The helper pipe signalled before its I/O completed.",
            )));
        }
        self.pending = false;
        result
    }

    fn result(&self, wait: bool) -> io::Result<u32> {
        let mut bytes = 0;
        // SAFETY: the pipe, pinned OVERLAPPED, event and the caller's buffer all remain
        // valid. A pending operation is always drained before any of these can be dropped.
        unsafe {
            GetOverlappedResult(
                self.server.handle(),
                self.overlapped.as_ref().get_ref(),
                &mut bytes,
                wait,
            )
        }
        .map_err(io::Error::other)?;
        Ok(bytes)
    }

    fn cancel(&mut self) -> io::Result<()> {
        // SAFETY: cancellation targets only this server's single pinned pending operation.
        let cancel = unsafe {
            CancelIoEx(
                self.server.handle(),
                Some(self.overlapped.as_ref().get_ref()),
            )
        };
        let result = self.result(true);
        self.pending = false;
        if let Err(error) = cancel
            && error.code() != ERROR_NOT_FOUND.to_hresult()
        {
            return Err(io::Error::other(error));
        }
        match result {
            Err(error) if has_code(&error, ERROR_OPERATION_ABORTED) => Ok(()),
            result => result.map(|_| ()),
        }
    }

    fn cancel_error(&mut self, error: io::Error) -> io::Error {
        match self.cancel() {
            Ok(()) => error,
            Err(cleanup) => io::Error::new(
                error.kind(),
                format!("{error} Draining the cancelled pipe operation failed: {cleanup}"),
            ),
        }
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.pending
            && let Err(error) = self.cancel()
        {
            eprintln!("Couldn't drain the owned helper pipe operation: {error}");
        }
    }
}

fn has_code(error: &io::Error, code: WIN32_ERROR) -> bool {
    error
        .get_ref()
        .and_then(|error| error.downcast_ref::<windows::core::Error>())
        .is_some_and(|error| error.code() == code.to_hresult())
}

#[cfg(test)]
mod tests;
