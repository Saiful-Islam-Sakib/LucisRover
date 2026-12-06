//! Starts the narrowly scoped storage helper on demand and exchanges one versioned request.

use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::mpsc,
    thread,
    time::Duration,
};

use lucis_rover_storage::helper::{HelperRequest, HelperResponse};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE},
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
        System::{
            IO::CancelSynchronousIo,
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Threading::GetProcessId,
        },
        UI::{
            Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{GUID, PCWSTR, w},
};

struct Pipe(HANDLE);

impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn perform(request: HelperRequest) -> Result<String, String> {
    let mut stream = launch_elevated("--pipe")?;
    serde_json::to_writer(&mut stream, &request)
        .map_err(|e| format!("Couldn't send the storage request: {e}"))?;
    stream
        .write_all(b"\n")
        .map_err(|e| format!("Couldn't finish the storage request: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("Couldn't flush the storage request: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("Couldn't read the storage helper response: {e}"))?;
    let response: HelperResponse =
        serde_json::from_str(&line).map_err(|e| format!("Invalid helper response: {e}"))?;
    if response.ok {
        Ok(response.message)
    } else {
        Err(response.message)
    }
}

/// Reads the file tables of NTFS `drives` through one elevated helper (one UAC prompt).
pub fn index_volumes(
    drives: &[char],
) -> Result<Vec<(char, Vec<lucis_rover_index::ntfs::MftRecord>)>, String> {
    let list: String = drives.iter().collect();
    let stream = launch_elevated(&format!("--index-pipe {list}"))?;
    let mut reader = BufReader::with_capacity(1 << 20, stream);
    drives
        .iter()
        .map(|&d| Ok((d, lucis_rover_index::ntfs::read_records(&mut reader)?)))
        .collect()
}

/// Starts the helper elevated with `mode <pipe-name>` and returns the verified connection.
fn launch_elevated(mode: &str) -> Result<File, String> {
    let helper = std::env::current_exe()
        .map_err(|e| format!("Couldn't locate Lucis Rover: {e}"))?
        .with_file_name("lucis-rover-helper.exe");
    if !helper.is_file() {
        return Err(format!(
            "The storage helper is missing next to Lucis Rover: {}",
            helper.display()
        ));
    }

    let pipe_id = GUID::new().map_err(|e| format!("Couldn't create a unique pipe name: {e}"))?;
    let pipe_name = format!(r"\\.\pipe\lucis-rover-{:032x}", pipe_id.to_u128());
    let pipe_w = wide(&pipe_name);
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(pipe_w.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            1 << 16,
            1 << 16,
            0,
            None,
        )
    };
    if pipe.is_invalid() {
        return Err(format!(
            "Couldn't create the helper communication pipe: {}",
            windows::core::Error::from_thread()
        ));
    }
    let pipe = Pipe(pipe);

    let helper_w = wide(&helper.to_string_lossy());
    let params_w = wide(&format!("{mode} {pipe_name}"));
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(helper_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut launch) }
        .map_err(|error| format!("Couldn't start the elevated storage helper: {error}"))?;
    let helper_process = Pipe(launch.hProcess);
    let helper_pid = unsafe { GetProcessId(helper_process.0) };
    if helper_pid == 0 {
        return Err("Couldn't verify the elevated storage helper process.".into());
    }

    connect_with_timeout(pipe.0)?;
    let mut client_pid = 0;
    unsafe { GetNamedPipeClientProcessId(pipe.0, &mut client_pid) }
        .map_err(|e| format!("Couldn't identify the storage helper: {e}"))?;
    if client_pid != helper_pid {
        return Err("An unexpected process connected to the storage helper pipe.".into());
    }

    let raw = pipe.0.0;
    std::mem::forget(pipe);
    Ok(unsafe { File::from_raw_handle(raw) })
}

fn connect_with_timeout(pipe: HANDLE) -> Result<(), String> {
    let raw = pipe.0 as usize;
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let result = unsafe { ConnectNamedPipe(HANDLE(raw as *mut _), None) };
        let _ = sender.send(result);
    });
    let result = match receiver.recv_timeout(Duration::from_secs(30)) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            unsafe {
                let _ = CancelSynchronousIo(HANDLE(worker.as_raw_handle() as *mut _));
            }
            let _ = worker.join();
            return Err("The elevated storage helper did not connect within 30 seconds.".into());
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = worker.join();
            return Err("The storage helper connection worker stopped unexpectedly.".into());
        }
    };
    worker
        .join()
        .map_err(|_| "The storage helper connection worker panicked.".to_owned())?;
    if let Err(error) = result
        && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
    {
        return Err(format!("The storage helper couldn't connect: {error}"));
    }
    Ok(())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
