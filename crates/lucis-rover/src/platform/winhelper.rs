//! One-use storage helper sessions with bounded frames and actual-process ownership.

use lucis_rover_platform::{
    pipe::{Control, Server},
    process::OwnedProcess,
};
use lucis_rover_storage::helper::{
    HelperAction, HelperRequest, HelperResponse, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
};
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Read, Write},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const INDEX_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const INDEX_MEMORY_BUDGET: usize = 512 * 1024 * 1024;

pub(crate) struct Completion<T> {
    pub(crate) result: Result<T, String>,
    pub(crate) exit_error: Option<String>,
}

impl<T> Completion<T> {
    pub(crate) fn new(result: Result<T, String>) -> Self {
        Self {
            result,
            exit_error: None,
        }
    }
}

impl Completion<String> {
    fn into_result(self) -> Result<String, String> {
        match (self.result, self.exit_error) {
            (result, None) => result,
            (Ok(message), Some(error)) => Ok(format!("{message}\nWarning: {error}")),
            (Err(message), Some(error)) => Err(format!("{message}\n{error}")),
        }
    }
}

pub fn perform(request: HelperRequest) -> Result<String, String> {
    perform_detailed(request).into_result()
}

pub(crate) fn perform_detailed(request: HelperRequest) -> Completion<String> {
    let bytes = match request_frame(&request) {
        Ok(bytes) => bytes,
        Err(error) => return Completion::new(Err(error)),
    };
    let session = match launch_elevated("--pipe") {
        Ok(session) => session,
        Err(error) => return Completion::new(Err(error)),
    };
    exchange(session, Control::default(), |pipe| {
        let read_only = matches!(request.action, HelperAction::ReadDriveHealth { .. });
        let result = (|| {
            pipe.stream(deadline(CONNECT_TIMEOUT, None))
                .write_all(&bytes)
                .map_err(|error| format!("Couldn't send the storage request: {error}"))?;
            let control = if read_only {
                deadline(READ_TIMEOUT, None)
            } else {
                Control::default()
            };
            response_frame(pipe.stream(control))
        })();
        let result = if read_only {
            result
        } else {
            result.map_err(|error| format!(
                "{error} The storage action's effects are unconfirmed. Rescan before retrying; it may have partially or fully completed."
            ))
        };
        let response = result?;
        if response.ok {
            Ok(response.message)
        } else if response.message.trim().is_empty() {
            Err(
                "The storage helper reported failure without details. Rescan before retrying."
                    .into(),
            )
        } else {
            Err(if read_only {
                response.message
            } else {
                format!(
                    "{} The action may have partially completed; rescan before retrying.",
                    response.message
                )
            })
        }
    })
}

/// Read-only MFT enumeration; cancellation closes the channel and waits for helper exit.
pub fn index_volumes(
    drives: &[char],
    cancel: &AtomicBool,
) -> Result<Vec<(char, Vec<lucis_rover_index::ntfs::MftRecord>)>, String> {
    if drives.is_empty() || drives.len() > 26 || !drives.iter().all(char::is_ascii_uppercase) {
        return Err("Invalid drives to index.".into());
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Fast indexing was cancelled before helper launch.".into());
    }
    let list: String = drives.iter().collect();
    let session = launch_elevated(&format!("--index-pipe {list}"))?;
    let completion = exchange(session, deadline(CONNECT_TIMEOUT, Some(cancel)), |pipe| {
        let mut reader =
            BufReader::with_capacity(1 << 20, pipe.stream(deadline(INDEX_TIMEOUT, Some(cancel))));
        let mut budget = INDEX_MEMORY_BUDGET;
        drives
            .iter()
            .map(|&drive| {
                lucis_rover_index::ntfs::read_records_with_budget(&mut reader, &mut budget)
                    .map(|records| (drive, records))
            })
            .collect()
    });
    match (completion.result, completion.exit_error) {
        (result, None) => result,
        (Ok(_), Some(error)) => Err(error),
        (Err(error), Some(exit)) => Err(format!("{error}\n{exit}")),
    }
}

fn deadline(timeout: Duration, cancel: Option<&AtomicBool>) -> Control<'_> {
    Control {
        deadline: Some(Instant::now() + timeout),
        cancel,
    }
}

fn request_frame(request: &HelperRequest) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec(request)
        .map_err(|error| format!("Couldn't encode the storage request: {error}"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("The storage request is too large; nothing was sent.".into());
    }
    Ok(bytes)
}

fn response_frame(reader: impl Read) -> Result<HelperResponse, String> {
    let mut line = Vec::new();
    BufReader::new(reader)
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|error| format!("Couldn't read the storage helper response: {error}"))?;
    if line.len() > MAX_RESPONSE_BYTES {
        return Err("The storage helper response exceeded its byte limit.".into());
    }
    if !line.ends_with(b"\n") {
        return Err("The storage helper closed without a complete response frame.".into());
    }
    serde_json::from_slice(&line)
        .map_err(|error| format!("Invalid storage helper response: {error}"))
}

struct Session {
    pipe: Option<Server>,
    process: Option<OwnedProcess>,
}

impl Session {
    fn create(launch: impl FnOnce(&OsStr) -> Result<OwnedProcess, String>) -> Result<Self, String> {
        let id = windows::core::GUID::new()
            .map_err(|error| format!("Couldn't create a unique helper pipe name: {error}"))?;
        let name = std::ffi::OsString::from(format!(r"\\.\pipe\lucis-rover-{:032x}", id.to_u128()));
        let pipe = Server::create(&name)
            .map_err(|error| format!("Couldn't create the helper communication pipe: {error}"))?;
        let process = launch(&name)?;
        Ok(Self {
            pipe: Some(pipe),
            process: Some(process),
        })
    }

    fn finish(&mut self) -> Result<(), String> {
        drop(self.pipe.take());
        let Some(process) = self.process.take() else {
            return Ok(());
        };
        match process.wait() {
            Ok(0) => Ok(()),
            Ok(code) => Err(format!("The storage helper exited with code {code}.")),
            Err(error) => Err(format!(
                "Couldn't confirm the storage helper's process exit: {error}"
            )),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            eprintln!("{error}");
        }
    }
}

fn exchange<T>(
    mut session: Session,
    mut control: Control<'_>,
    work: impl FnOnce(&mut Server) -> Result<T, String>,
) -> Completion<T> {
    control.deadline = Some(
        control
            .deadline
            .unwrap_or_else(|| Instant::now() + CONNECT_TIMEOUT),
    );
    let result = (|| {
        let process = session
            .process
            .as_ref()
            .ok_or("Missing owned helper process.")?;
        let expected = process
            .id()
            .map_err(|error| format!("Couldn't identify the helper: {error}"))?;
        let pipe = session.pipe.as_mut().ok_or("Missing owned helper pipe.")?;
        pipe.connect(control)
            .map_err(|error| format!("The storage helper couldn't connect: {error}"))?;
        let actual = pipe
            .client_process_id()
            .map_err(|error| format!("Couldn't identify the helper pipe client: {error}"))?;
        if actual != expected {
            return Err(
                "An unexpected process connected to the storage helper pipe; no request was sent."
                    .into(),
            );
        }
        if !process.is_running().map_err(|error| {
            format!("Couldn't verify the original helper process is still running: {error}")
        })? {
            return Err("The original helper exited before its connection was verified; no request was sent.".into());
        }
        work(pipe)
    })();
    Completion {
        result,
        exit_error: session.finish().err(),
    }
}

fn launch_elevated(mode: &str) -> Result<Session, String> {
    let helper = std::env::current_exe()
        .map_err(|error| format!("Couldn't locate Lucis Rover: {error}"))?
        .with_file_name("lucis-rover-helper.exe");
    if !lucis_rover_core::path::os_path(&helper).is_file() {
        return Err(format!(
            "The storage helper is missing next to Lucis Rover: {}",
            helper.display()
        ));
    }
    Session::create(|name| {
        let mut parameters = std::ffi::OsString::from(format!("{mode} "));
        parameters.push(name);
        OwnedProcess::elevated(&helper, &parameters)
            .map_err(|error| format!("Couldn't start the elevated storage helper: {error}"))
    })
}

#[cfg(test)]
mod tests;
