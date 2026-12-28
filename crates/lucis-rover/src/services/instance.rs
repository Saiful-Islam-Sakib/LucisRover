//! One running copy per user and session (Settings › Startup): opening Lucis Rover again hands
//! the folder to the running window, which opens it in a new tab and comes to the front.
//!
//! The pipe name carries the app version, so after an update the new version opens its own
//! window instead of handing over to the old one (the launcher would read that early exit as a
//! failed start), and elevation, so an administrator window is never reached from a normal one.

use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use lucis_rover_platform::pipe::{self, Control, Server};

/// Passed by the app itself (restart, renderer fallback, folders opened in a new window) so the new
/// copy opens its own window even when one is running.
pub(crate) const NEW_WINDOW: &str = "--new-window";
/// The window's answers: it took the launch, or its setting asks for a window per launch.
const TAKEN: u8 = 1;
const OPEN_SEPARATELY: u8 = 2;
/// The longest path accepted, in UTF-16 units (Windows' own long-path limit).
const MAX_UNITS: u32 = 32_767;

pub(crate) fn pipe_name() -> OsString {
    let session = crate::win::session_id().unwrap_or(0);
    let user = lucis_rover_platform::identity::current_user_sid()
        .unwrap_or_else(|_| std::env::var("USERNAME").unwrap_or_default());
    let admin = if crate::win::is_elevated() {
        "-admin"
    } else {
        ""
    };
    format!(
        r"\\.\pipe\LucisRover-{}-{session}-{user}{admin}",
        env!("CARGO_PKG_VERSION")
    )
    .into()
}

/// Becomes the window later launches hand over to; `None` when another copy already is.
pub(crate) fn claim(name: &OsStr) -> Option<Server> {
    Server::create(name).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HandOver {
    /// The running window took the folder; this copy should exit.
    Delivered,
    /// No window is running for this user, session and version.
    NoWindow,
    /// The running window's setting is "New window": this copy opens its own.
    OpenSeparately,
}

/// Gives `open` (or nothing: "just show yourself") to the running window.
pub(crate) fn hand_over(name: &OsStr, open: Option<&Path>) -> io::Result<HandOver> {
    let Some(mut pipe) = pipe::open_existing(name, Duration::from_secs(3))? else {
        return Ok(HandOver::NoWindow);
    };
    // Without this the window can only flash in the taskbar; a failure costs only that.
    let _ = pipe::allow_server_foreground(&pipe);
    pipe.write_all(&encode(open))?;
    let mut ack = [0u8; 1];
    pipe.read_exact(&mut ack)?;
    Ok(if ack[0] == OPEN_SEPARATELY {
        HandOver::OpenSeparately
    } else {
        HandOver::Delivered
    })
}

/// Serves launches until `cancel` is set, passing each one's folder to `deliver`, or, while
/// `separate` is set (the window's live "New window" setting), telling the launch to open its
/// own window. A client that sends something malformed or stalls is dropped; only pipe
/// failures end the loop.
pub(crate) fn listen(
    mut server: Server,
    cancel: &AtomicBool,
    separate: &AtomicBool,
    mut deliver: impl FnMut(Option<PathBuf>),
) -> io::Result<()> {
    loop {
        let waiting = Control {
            deadline: None,
            cancel: Some(cancel),
        };
        match server.connect(waiting) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => return Ok(()),
            Err(error) => return Err(error),
        }
        let talking = Control {
            deadline: Some(Instant::now() + Duration::from_secs(2)),
            cancel: Some(cancel),
        };
        let take = !separate.load(Ordering::Relaxed);
        let received = receive(&mut server.stream(talking), take);
        server.disconnect()?;
        match received {
            Ok(open) if take => deliver(open),
            Ok(_) => {}
            Err(error) => {
                lucis_rover_services::log!(Warning, "Ignored a launch hand-over: {error}")
            }
        }
    }
}

fn receive(stream: &mut (impl Read + Write), take: bool) -> io::Result<Option<PathBuf>> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let units = u32::from_le_bytes(len);
    if units > MAX_UNITS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The path is too long.",
        ));
    }
    let mut bytes = vec![0u8; units as usize * 2];
    stream.read_exact(&mut bytes)?;
    stream.write_all(&[if take { TAKEN } else { OPEN_SEPARATELY }])?;
    // Disconnecting discards unread data, so wait for the launch to read the answer and hang
    // up (or the deadline); otherwise it sees a failure and opens a window of its own.
    let _ = stream.read(&mut [0u8; 1]);
    Ok(decode(&bytes))
}

fn encode(open: Option<&Path>) -> Vec<u8> {
    let units: Vec<u16> = open.map_or_else(Vec::new, |p| p.as_os_str().encode_wide().collect());
    let mut out = (units.len() as u32).to_le_bytes().to_vec();
    out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    out
}

fn decode(bytes: &[u8]) -> Option<PathBuf> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    (!units.is_empty()).then(|| OsString::from_wide(&units).into())
}

#[cfg(test)]
mod tests;
