use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::mpsc::SyncSender,
    thread,
    time::{Duration, Instant},
};

use lucis_rover_platform::process::OwnedProcess;
use serde::{Deserialize, Serialize};

use crate::{
    platform::{dirs::AppDirs, process::RunningProcess},
    services::tasks::CancelToken,
};

use super::{Completion, Control, Ended, control};
use crate::cloud::{Conn, Rc, Status, Tools, access::MountPermit, clean_error};

const POLL: Duration = Duration::from_millis(250);

trait Process {
    fn poll(&mut self) -> Result<Option<Exit>, String>;
    fn ready(&mut self) -> Result<bool, String>;
    fn stop(&mut self, accept_open_writers: bool) -> Result<control::Stop, String>;
    fn root(&self) -> PathBuf;
    /// Lets the drive outlive the app; the next launch takes it back.
    fn release(&mut self) -> Result<(), String>;
    /// Ends the process without waiting for uploads.
    fn kill(&mut self) -> Result<(), String>;
}

struct Exit {
    success: bool,
    message: String,
}

/// The rclone process: started by this run, or taken back from an earlier one.
enum Child {
    Started(Box<RunningProcess>),
    Reclaimed(OwnedProcess),
    /// Only while switching from one to the other.
    Gone,
}

struct Native {
    id: String,
    process: Child,
    pid: u32,
    root: PathBuf,
    control: control::Client,
    read_only: bool,
}

/// What a later launch needs to take back a released drive. Kept in Windows Credential Manager
/// because it holds the drive's private control password.
#[derive(Serialize, Deserialize)]
struct Survivor {
    pid: u32,
    created: u64,
    port: u16,
    password: String,
    #[serde(with = "lucis_rover_core::path_serde")]
    root: PathBuf,
}

fn survivor_target(id: &str) -> OsString {
    format!("LucisRover/cloud-drive/{id}").into()
}

/// Whether a drive of this connection was left running by an earlier run.
pub(super) fn left_running(id: &str) -> bool {
    matches!(
        lucis_rover_platform::credentials::read(&survivor_target(id)),
        Ok(Some(_))
    )
}

fn forget_survivor(id: &str) -> Result<(), String> {
    lucis_rover_platform::credentials::delete(&survivor_target(id))
        .map_err(|error| format!("Couldn't clear the saved cloud drive record: {error}"))
}

impl Process for Native {
    fn poll(&mut self) -> Result<Option<Exit>, String> {
        let exit = match &mut self.process {
            Child::Started(process) => {
                match process.poll().map_err(|error| error.to_string())? {
                    Some(status) => Some(Exit {
                        success: status.success(),
                        message: format!(
                            "rclone exited ({status}): {}. Upload completion is not inferred; cached data was kept.",
                            clean_error(&String::from_utf8_lossy(process.recent_stderr()))
                        ),
                    }),
                    None => {
                        self.control.observe(process.recent_stderr())?;
                        None
                    }
                }
            }
            Child::Reclaimed(process) => process
                .poll()
                .map_err(|error| error.to_string())?
                .map(|code| Exit {
                    success: code == 0,
                    message: format!(
                        "rclone exited (code {code}). Upload completion is not inferred; cached data was kept."
                    ),
                }),
            Child::Gone => return Err("The cloud process handle was lost.".into()),
        };
        if exit.is_some() {
            forget_survivor(&self.id)?;
        }
        Ok(exit)
    }

    fn ready(&mut self) -> Result<bool, String> {
        match std::fs::metadata(&self.root) {
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!("Couldn't inspect the cloud drive: {error}")),
        }
    }

    fn stop(&mut self, accept_open_writers: bool) -> Result<control::Stop, String> {
        control::stop(
            &mut self.control.remote(self.pid),
            self.read_only,
            accept_open_writers,
        )
    }

    fn root(&self) -> PathBuf {
        self.root.clone()
    }

    fn release(&mut self) -> Result<(), String> {
        let Child::Started(_) = &self.process else {
            // Taken back from an earlier run: its record is still saved.
            return Ok(());
        };
        let port = self.control.port().ok_or(
            "The cloud drive's control isn't ready yet, so it can't keep running after closing.",
        )?;
        let Child::Started(running) = std::mem::replace(&mut self.process, Child::Gone) else {
            unreachable!()
        };
        let released = (*running)
            .release()
            .map_err(|error| format!("Couldn't keep the cloud drive running: {error}"))?;
        let created = released.creation_time();
        self.process = Child::Reclaimed(released);
        let record = Survivor {
            pid: self.pid,
            created: created
                .map_err(|error| format!("Couldn't identify the cloud process: {error}"))?,
            port,
            password: self.control.password().to_owned(),
            root: self.root.clone(),
        };
        let bytes = serde_json::to_vec(&record)
            .map_err(|error| format!("Couldn't save the cloud drive record: {error}"))?;
        lucis_rover_platform::credentials::write(&survivor_target(&self.id), &bytes)
            .map_err(|error| format!("Couldn't save the cloud drive record: {error}"))
    }

    fn kill(&mut self) -> Result<(), String> {
        match &mut self.process {
            Child::Started(process) => process
                .terminate_and_wait()
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Child::Reclaimed(process) => process.terminate().map_err(|e| e.to_string()),
            Child::Gone => Err("The cloud process handle was lost.".into()),
        }
        .map_err(|error| format!("Couldn't end the cloud process: {error}"))
    }
}

pub(super) fn run(
    conn: Conn,
    permit: MountPermit,
    control: Control,
    updates: SyncSender<Status>,
    cancel: CancelToken,
) -> Completion {
    let process = match reclaim(&conn, &control)? {
        Some(process) => process,
        None => match prepare(&conn, &permit, &control, &cancel)? {
            Some(process) => process,
            None => return Ok(Ended::Stopped),
        },
    };
    drive(
        process,
        &control,
        &updates,
        &cancel,
        Duration::from_secs(45),
    )
}

/// Stops a drive an earlier run left running, for the uninstaller. `control` already asks to
/// stop; force it to give up waiting for uploads.
pub(super) fn stop_survivor(
    conn: &Conn,
    control: &Control,
    updates: &SyncSender<Status>,
) -> Completion {
    match reclaim(conn, control)? {
        Some(process) => drive(
            process,
            control,
            updates,
            &CancelToken::default(),
            Duration::from_secs(45),
        ),
        None => Ok(Ended::Stopped),
    }
}

/// Takes back a drive an earlier run left running. A record whose process has ended, or whose
/// process ID now names another program, is cleared.
fn reclaim(conn: &Conn, control: &Control) -> Result<Option<Native>, String> {
    let target = survivor_target(&conn.id);
    let Some(bytes) = lucis_rover_platform::credentials::read(&target)
        .map_err(|error| format!("Couldn't read the saved cloud drive record: {error}"))?
    else {
        return Ok(None);
    };
    let Ok(record) = serde_json::from_slice::<Survivor>(&bytes) else {
        forget_survivor(&conn.id)?;
        return Ok(None);
    };
    let Ok(process) = OwnedProcess::reclaim_verified(record.pid, record.created) else {
        forget_survivor(&conn.id)?;
        return Ok(None);
    };
    control.process_started(record.pid);
    Ok(Some(Native {
        id: conn.id.clone(),
        process: Child::Reclaimed(process),
        pid: record.pid,
        root: record.root,
        control: control::Client::resume(conn.remote(), record.password, record.port),
        read_only: conn.read_only,
    }))
}

fn prepare(
    conn: &Conn,
    permit: &MountPermit,
    control: &Control,
    cancel: &CancelToken,
) -> Result<Option<Native>, String> {
    let cancelled = || permit.cancelled() || cancel.is_cancelled() || control.stop_requested();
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
    let target = match &conn.folder {
        Some(folder) => {
            prepare_folder(folder)?;
            Target::Folder(folder.clone())
        }
        None => {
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
            Target::Letter(permit.reserve_letter(&candidates)?)
        }
    };
    let controller = control::Client::new(conn.remote())?;
    let cache = AppDirs::discover()
        .data
        .ok_or("The cloud cache settings folder is unavailable.")?
        .join("cloud-cache");
    let cache = crate::cloud::config::external_path(&cache, "the cloud cache path")?;
    let mut rc = Rc::open()?;
    crate::cloud::backend::confirm_connection(&mut rc, conn, cancel.flag())?;
    let mut command = mount_command(&rc, conn, &target, cache)?;
    controller.configure(&mut command);
    if cancelled() {
        return Ok(None);
    }
    let process = RunningProcess::start(&mut command, 16_384)
        .map_err(|error| format!("Couldn't start the contained cloud process: {error}"))?;
    let pid = process.id();
    control.process_started(pid);
    Ok(Some(Native {
        id: conn.id.clone(),
        process: Child::Started(Box::new(process)),
        pid,
        root: match target {
            Target::Letter(letter) => crate::cloud::drive_root(letter),
            Target::Folder(folder) => folder,
        },
        control: controller,
        read_only: conn.read_only,
    }))
}

/// Where rclone mounts a connection.
enum Target {
    Letter(char),
    Folder(PathBuf),
}

/// rclone mounts at a folder that doesn't exist yet, inside one that does. An empty folder left
/// from an earlier mount is removed; anything else there is refused rather than hidden.
fn prepare_folder(folder: &Path) -> Result<(), String> {
    let parent = folder
        .parent()
        .filter(|parent| folder.is_absolute() && !parent.as_os_str().is_empty())
        .ok_or("The cloud drive folder must be a full path inside another folder, such as C:\\Users\\you\\Cloud drives\\Files.")?;
    std::fs::create_dir_all(parent).map_err(|error| {
        format!(
            "Couldn't create the folder that holds the cloud drive ({}): {error}",
            parent.display()
        )
    })?;
    match std::fs::symlink_metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Couldn't check the cloud drive folder: {error}")),
        Ok(meta) if meta.is_dir() => {
            match std::fs::read_dir(folder).map(|mut entries| entries.next().is_none()) {
                Ok(true) => std::fs::remove_dir(folder).map_err(|error| {
                    format!(
                        "Couldn't prepare the empty cloud drive folder {}: {error}",
                        folder.display()
                    )
                }),
                Ok(false) => Err(format!(
                    "{} already has files in it. Choose an empty or new folder for the cloud drive.",
                    folder.display()
                )),
                Err(error) => Err(format!("Couldn't check the cloud drive folder: {error}")),
            }
        }
        Ok(_) => Err(format!(
            "{} is a file. Choose a new folder for the cloud drive.",
            folder.display()
        )),
    }
}

fn mount_command(
    rc: &Rc,
    conn: &Conn,
    target: &Target,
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
    command.arg("mount").arg(conn.remote());
    match target {
        // Network mode works only with drive letters.
        Target::Letter(letter) => {
            command
                .arg(format!("{letter}:"))
                .arg("--network-mode")
                .arg("--volname")
                .arg(format!(r"\\cloud\{}", volume.trim()));
        }
        Target::Folder(folder) => {
            command.arg(folder);
        }
    }
    command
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
    let mut forced = false;
    loop {
        if control.take_force() && !forced {
            forced = true;
            stopping = false;
            if let Err(error) = process.kill() {
                forced = false;
                report(error, &mut diagnostic, updates)?;
            }
        }
        if control.take_release() && !forced {
            if on && !stopping && requested.is_none() {
                match process.release() {
                    Ok(()) => return Ok(Ended::Released),
                    // Closing pauses on this error and offers Disconnect instead.
                    Err(error) => report(error, &mut diagnostic, updates)?,
                }
            } else if !on {
                // Nothing to keep: no program can use a drive that never appeared.
                stopping = true;
            }
        }
        let new_cancel = cancel.is_cancelled() && !cancelled;
        cancelled |= new_cancel;
        let stop = (control.take_stop() || new_cancel) && !forced;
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
                        format!("{error} The drive and its cached files were kept."),
                        &mut diagnostic,
                        updates,
                    )?;
                }
            }
        }
        match process.poll() {
            Ok(Some(_)) if forced => return Ok(Ended::Forced),
            Ok(Some(exit)) if requested.is_some() && exit.success => {
                return if timeout_handled {
                    Err("The cloud drive didn't appear in time. Its contained process exited; cached data was kept, not claimed uploaded.".into())
                } else {
                    Ok(Ended::Stopped)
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
                    updates.send(Status::On(process.root())).map_err(|_| {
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
