use std::{
    path::PathBuf,
    sync::mpsc::SyncSender,
    thread,
    time::{Duration, Instant},
};

use crate::{
    platform::{dirs::AppDirs, process::RunningProcess},
    services::tasks::CancelToken,
};

use super::{Completion, Control};
use crate::cloud::{Conn, Rc, Status, Tools, access::MountPermit, clean_error};

const POLL: Duration = Duration::from_millis(250);

trait Process {
    fn poll(&mut self) -> Result<Option<String>, String>;
    fn ready(&mut self) -> Result<bool, String>;
    fn stop(&mut self) -> Result<(), String>;
    fn letter(&self) -> char;
}

struct Native {
    process: RunningProcess,
    letter: char,
}

impl Process for Native {
    fn poll(&mut self) -> Result<Option<String>, String> {
        self.process
            .poll()
            .map(|status| {
                status.map(|status| {
                    format!(
                        "rclone exited ({status}): {}. Upload completion is not inferred; cached data was kept.",
                        clean_error(&String::from_utf8_lossy(self.process.recent_stderr()))
                    )
                })
            })
            .map_err(|error| error.to_string())
    }

    fn ready(&mut self) -> Result<bool, String> {
        match std::fs::metadata(crate::cloud::drive_root(self.letter)) {
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!("Couldn't inspect the cloud drive: {error}")),
        }
    }

    fn stop(&mut self) -> Result<(), String> {
        self.process
            .terminate_and_wait()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn letter(&self) -> char {
        self.letter
    }
}

pub(super) fn run(
    conn: Conn,
    permit: MountPermit,
    control: Control,
    updates: SyncSender<Status>,
    cancel: CancelToken,
) -> Completion {
    let Some(process) = prepare(&conn, &permit, &control, &cancel)? else {
        return Ok(());
    };
    drive(
        process,
        &control,
        &updates,
        &cancel,
        Duration::from_secs(45),
    )
}

fn prepare(
    conn: &Conn,
    permit: &MountPermit,
    control: &Control,
    cancel: &CancelToken,
) -> Result<Option<Native>, String> {
    let cancelled = || {
        permit.cancelled()
            || cancel.is_cancelled()
            || control.0.load(std::sync::atomic::Ordering::Acquire)
    };
    if cancelled() {
        return Ok(None);
    }
    if conn
        .letter
        .is_some_and(|letter| !letter.is_ascii_alphabetic())
    {
        return Err("The requested cloud drive letter must be A through Z.".into());
    }
    let _configuration =
        lucis_rover_platform::credentials::StoreLock::acquire(Duration::from_secs(30))
            .map_err(|error| format!("Couldn't serialize cloud mount preparation: {error}"))?;
    if cancelled() {
        return Ok(None);
    }
    let tools = Tools::detect();
    if tools.rclone.is_none() {
        return Err("rclone isn't installed.".into());
    }
    if !tools.winfsp {
        return Err(
            "WinFsp isn't installed; it's needed to show the connection as a drive.".into(),
        );
    }
    let free = crate::network::free_letters();
    let candidates = match conn.letter {
        Some(letter) => {
            let letter = letter.to_ascii_uppercase();
            if !free.contains(&letter) {
                return Err(format!("Drive {letter}: is already in use."));
            }
            vec![letter]
        }
        None => free,
    };
    let letter = permit.reserve_letter(&candidates)?;
    let rc = Rc::open()?;
    let cache = AppDirs::discover()
        .data
        .ok_or("The cloud cache settings folder is unavailable.")?
        .join("cloud-cache");
    let mut command = mount_command(&rc, conn, letter, cache);
    if cancelled() {
        return Ok(None);
    }
    let process = RunningProcess::start(&mut command, 16_384)
        .map_err(|error| format!("Couldn't start the contained cloud process: {error}"))?;
    Ok(Some(Native { process, letter }))
}

fn mount_command(rc: &Rc, conn: &Conn, letter: char, cache: PathBuf) -> std::process::Command {
    let volume: String = conn
        .name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || " -_.".contains(character) {
                character
            } else {
                '_'
            }
        })
        .collect();
    let mut command = rc.cmd();
    command
        .arg("mount")
        .arg(conn.remote())
        .arg(format!("{letter}:"))
        .arg("--network-mode")
        .arg("--volname")
        .arg(format!(r"\\cloud\{}", volume.trim()))
        .args(["--vfs-cache-mode", "full", "--dir-cache-time", "30s"])
        .args(["--log-level", "NOTICE"])
        .arg("--cache-dir")
        .arg(cache);
    if conn.read_only {
        command.arg("--read-only");
    }
    command
}

fn drive(
    mut process: impl Process,
    control: &Control,
    updates: &SyncSender<Status>,
    cancel: &CancelToken,
    startup_timeout: Duration,
) -> Completion {
    let started = Instant::now();
    let mut on = false;
    let mut cancelled = false;
    let mut timeout_handled = false;
    let mut diagnostic = None;
    loop {
        let new_cancel = cancel.is_cancelled() && !cancelled;
        cancelled |= new_cancel;
        let stop = control.take_stop() || new_cancel;
        let timed_out = !on && !timeout_handled && started.elapsed() >= startup_timeout;
        if stop || timed_out {
            timeout_handled |= timed_out;
            match process.stop() {
                Ok(()) if timed_out => {
                    return Err("The cloud drive didn't appear in time. Its contained process exited; cached data was kept, not claimed uploaded.".into());
                }
                Ok(()) => return Ok(()),
                Err(error) => {
                    report(
                        format!(
                            "Cloud process exit is unconfirmed: {error}. Ownership and cache were retained; retry disconnect after inspection."
                        ),
                        &mut diagnostic,
                        updates,
                    )?;
                }
            }
        }
        match process.poll() {
            Ok(Some(exit)) => return Err(exit),
            Ok(None) => {}
            Err(error) => {
                report(
                    format!(
                        "Cloud process monitoring failed: {error}. Ownership and cache were retained; retry disconnect after inspection."
                    ),
                    &mut diagnostic,
                    updates,
                )?;
            }
        }
        if !on && diagnostic.is_none() {
            match process.ready() {
                Ok(true) => {
                    updates.send(Status::On(process.letter())).map_err(|_| {
                        "The cloud connection result owner closed; process/cache completion is unconfirmed.".to_owned()
                    })?;
                    on = true;
                }
                Ok(false) => {}
                Err(error) => report(error, &mut diagnostic, updates)?,
            }
        }
        thread::sleep(POLL);
    }
}

fn report(
    error: String,
    diagnostic: &mut Option<String>,
    updates: &SyncSender<Status>,
) -> Result<(), String> {
    if diagnostic.as_ref() != Some(&error) {
        updates
            .send(Status::Error(error.clone()))
            .map_err(|_| format!("The cloud result owner closed. {error}"))?;
        *diagnostic = Some(error);
    }

    Ok(())
}

#[cfg(test)]
mod tests;
