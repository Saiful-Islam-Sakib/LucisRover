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

use super::{Completion, Control, control};
use crate::cloud::{Conn, Rc, Status, Tools, access::MountPermit, clean_error};

const POLL: Duration = Duration::from_millis(250);

trait Process {
    fn poll(&mut self) -> Result<Option<Exit>, String>;
    fn ready(&mut self) -> Result<bool, String>;
    fn stop(&mut self, accept_open_writers: bool) -> Result<control::Stop, String>;
    fn letter(&self) -> char;
}

struct Exit {
    success: bool,
    message: String,
}

struct Native {
    process: RunningProcess,
    letter: char,
    control: control::Client,
    read_only: bool,
}

impl Process for Native {
    fn poll(&mut self) -> Result<Option<Exit>, String> {
        if let Some(status) = self.process.poll().map_err(|error| error.to_string())? {
            return Ok(Some(Exit {
                success: status.success(),
                message: format!(
                    "rclone exited ({status}): {}. Upload completion is not inferred; cached data was kept.",
                    clean_error(&String::from_utf8_lossy(self.process.recent_stderr()))
                ),
            }));
        }
        self.control.observe(self.process.recent_stderr())?;
        Ok(None)
    }

    fn ready(&mut self) -> Result<bool, String> {
        match std::fs::metadata(crate::cloud::drive_root(self.letter)) {
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!("Couldn't inspect the cloud drive: {error}")),
        }
    }

    fn stop(&mut self, accept_open_writers: bool) -> Result<control::Stop, String> {
        control::stop(
            &mut self.control.remote(&self.process),
            self.read_only,
            accept_open_writers,
        )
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
    crate::cloud::config_pairs(conn.kind, &conn.values, false)?;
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
    let controller = control::Client::new(conn.remote())?;
    let cache = AppDirs::discover()
        .data
        .ok_or("The cloud cache settings folder is unavailable.")?
        .join("cloud-cache");
    let cache = crate::cloud::config::external_path(&cache, "the cloud cache path")?;
    let mut rc = Rc::open()?;
    crate::cloud::backend::confirm_connection(&mut rc, conn, cancel.flag())?;
    let mut command = mount_command(&rc, conn, letter, cache)?;
    controller.configure(&mut command);
    if cancelled() {
        return Ok(None);
    }
    let process = RunningProcess::start(&mut command, 16_384)
        .map_err(|error| format!("Couldn't start the contained cloud process: {error}"))?;
    control.process_started(process.id());
    Ok(Some(Native {
        process,
        letter,
        control: controller,
        read_only: conn.read_only,
    }))
}

fn mount_command(
    rc: &Rc,
    conn: &Conn,
    letter: char,
    cache: PathBuf,
) -> Result<std::process::Command, String> {
    let cache = crate::cloud::config::external_path(&cache, "the cloud cache path")?;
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
    Ok(command)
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
    let mut stopping = false;
    let mut requested = None;
    let mut progress = None;
    let mut wait_reported = false;
    loop {
        let new_cancel = cancel.is_cancelled() && !cancelled;
        cancelled |= new_cancel;
        let stop = control.take_stop() || new_cancel;
        let timed_out = !on && !timeout_handled && started.elapsed() >= startup_timeout;
        if stop || timed_out {
            timeout_handled |= timed_out;
            stopping = true;
        }
        if stopping {
            // No program can have a file open on a drive that never appeared.
            match process.stop(control.open_writers_accepted() || !on) {
                Ok(control::Stop::Pending { queued, uploading }) => {
                    if progress != Some((queued, uploading)) {
                        publish(Status::Draining { queued, uploading }, updates)?;
                        progress = Some((queued, uploading));
                    }
                }
                Ok(control::Stop::Requested) => {
                    requested.get_or_insert_with(Instant::now);
                    stopping = false;
                    publish(Status::Disconnecting, updates)?;
                }
                Err(error) => {
                    stopping = false;
                    report(
                        format!(
                            "Cloud disconnect is unconfirmed: {error}. Ownership and cache were retained; retry disconnect after inspection."
                        ),
                        &mut diagnostic,
                        updates,
                    )?;
                }
            }
        }
        match process.poll() {
            Ok(Some(exit)) if requested.is_some() && exit.success => {
                return if timeout_handled {
                    Err("The cloud drive didn't appear in time. Its contained process exited; cached data was kept, not claimed uploaded.".into())
                } else {
                    Ok(())
                };
            }
            Ok(Some(exit)) => return Err(exit.message),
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
        if requested.is_some_and(|at| at.elapsed() >= Duration::from_secs(30)) && !wait_reported {
            wait_reported = true;
            report(
                "Cloud graceful stop has not reached actual exit. Ownership/cache were retained; no forced termination was performed.".into(),
                &mut diagnostic,
                updates,
            )?;
        }
        if !on && diagnostic.is_none() && !stopping && requested.is_none() {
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

fn publish(status: Status, updates: &SyncSender<Status>) -> Result<(), String> {
    updates.send(status).map_err(|_| {
        "The cloud connection result owner closed; process/cache completion is unconfirmed.".into()
    })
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
