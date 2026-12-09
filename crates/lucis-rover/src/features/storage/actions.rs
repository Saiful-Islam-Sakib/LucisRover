use super::state::{LinuxMount, Storage};
use crate::{
    services::tasks::{self, CancelToken, Task, TaskError, TaskOutcome, Wake},
    wsl::MountOutcome,
};
use lucis_rover_storage::{
    Disk, Partition, Snapshot,
    helper::{HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest},
};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) struct LinuxTarget {
    pub(super) disk: Disk,
    pub(super) partition: Partition,
    pub(super) distro: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LinuxOperation {
    Mount(bool),
    Remount(bool),
    Unmount,
    Check,
}

#[derive(Clone)]
pub(super) enum Request {
    Eject(char),
    Image(PathBuf),
    Helper(HelperAction),
    Linux {
        target: Box<LinuxTarget>,
        operation: LinuxOperation,
    },
}

impl Request {
    fn name(&self) -> &'static str {
        match self {
            Self::Eject(_) => "storage-eject",
            Self::Image(_) => "storage-image-mount",
            Self::Helper(_) => "storage-helper",
            Self::Linux { operation, .. } => match operation {
                LinuxOperation::Mount(_) => "linux-mount",
                LinuxOperation::Remount(_) => "linux-remount",
                LinuxOperation::Unmount => "linux-unmount",
                LinuxOperation::Check => "linux-mount-check",
            },
        }
    }

    fn read_only(&self) -> bool {
        matches!(
            self,
            Self::Linux {
                operation: LinuxOperation::Check,
                ..
            }
        )
    }
}

pub(super) enum Effect {
    Done(String),
    Mounted(PathBuf, bool),
    Unmounted(String),
    Checked(Option<bool>),
}

pub(super) struct Report {
    result: Result<Effect, String>,
    notices: Vec<String>,
    errors: Vec<String>,
    uncertain: bool,
}

impl Report {
    fn simple(result: Result<Effect, String>) -> Self {
        let uncertain = result.is_err();
        Self {
            result,
            notices: vec![],
            errors: vec![],
            uncertain,
        }
    }

    fn linux<T>(outcome: MountOutcome<T>, map: impl FnOnce(T) -> Effect) -> Self {
        Self {
            result: outcome.result.map(map),
            notices: outcome.notices,
            errors: outcome.errors,
            uncertain: outcome.uncertain,
        }
    }

    fn helper(completion: crate::winhelper::Completion<String>) -> Self {
        let mut report = Self::simple(completion.result.map(Effect::Done));
        report.errors.extend(completion.exit_error);
        report
    }

    fn image(path: &Path, dispatch: impl FnOnce(&Path) -> Result<(), String>) -> Self {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        Self::simple(
            dispatch(path)
                .map(|()| Effect::Done(format!("Mounting {name}…")))
                .map_err(|error| format!("Couldn't mount {name}: {error}")),
        )
    }
}

struct Pending {
    request: Request,
    task: Task<Report>,
}

#[derive(Default)]
pub(super) struct Actions {
    pending: Option<Pending>,
    closing: bool,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Update {
    pub(super) notices: Vec<String>,
    pub(super) navigate: Option<PathBuf>,
    pub(super) rescan: bool,
    pub(super) failed: bool,
}

impl Actions {
    fn ready(&self) -> Result<(), String> {
        if self.closing {
            Err("Choose Keep running before starting another storage action.".into())
        } else if self.pending.is_some() {
            Err("Wait for the current storage action to finish before starting another.".into())
        } else {
            Ok(())
        }
    }

    fn start_using(
        &mut self,
        request: Request,
        spawn: impl FnOnce(&Request) -> Result<Task<Report>, TaskError>,
    ) -> Result<(), String> {
        self.ready()?;
        let task = spawn(&request).map_err(|error| error.to_string())?;
        self.pending = Some(Pending { request, task });
        self.error = None;
        Ok(())
    }

    fn poll(&mut self) -> Option<(Request, TaskOutcome<Report>)> {
        let outcome = self.pending.as_mut()?.task.try_outcome()?;
        let pending = self.pending.take()?;
        Some((pending.request, outcome))
    }
}

impl LinuxMount {
    fn on_disk(&self, disk: &Disk) -> bool {
        self.disk_number == disk.number
            && self.disk_size == disk.size
            && self.disk_serial == disk.serial
    }

    fn matches(&self, target: &LinuxTarget) -> bool {
        self.on_disk(&target.disk) && self.partition_number == target.partition.number
    }

    fn at(target: &LinuxTarget, writable: bool, uncertain: bool) -> Self {
        Self {
            disk_number: target.disk.number,
            disk_size: target.disk.size,
            disk_serial: target.disk.serial.clone(),
            partition_number: target.partition.number,
            distro: target.distro.clone(),
            writable,
            uncertain,
        }
    }
}

impl Storage {
    pub(crate) fn from_saved(mut records: Vec<LinuxMount>) -> Self {
        for record in &mut records {
            record.uncertain = true;
        }
        Self {
            linux_mounts: records,
            ..Self::default()
        }
    }

    pub(crate) fn actions_running(&self) -> bool {
        self.actions.pending.is_some()
    }

    pub(crate) fn changing_storage(&self) -> bool {
        self.actions
            .pending
            .as_ref()
            .is_some_and(|pending| !pending.request.read_only())
    }

    pub(crate) fn block_actions(&mut self) {
        self.actions.closing = true;
    }

    pub(crate) fn resume_actions(&mut self) {
        self.actions.closing = false;
    }

    pub(super) fn action_error(&self) -> Option<&str> {
        self.actions.error.as_deref()
    }

    pub(crate) fn persistence_error(&self) -> Option<&str> {
        self.mounts_error.as_deref()
    }

    pub(crate) fn persistence_pending(&self) -> bool {
        self.mounts_dirty || self.mounts_error.is_some()
    }

    pub(crate) fn observe_persistence(&mut self, error: Option<&str>, confirmed: bool) {
        if confirmed {
            self.mounts_dirty = false;
            self.mounts_error = None;
        } else if let Some(error) = error
            && self.mounts_error.as_deref() != Some(error)
        {
            self.mounts_error = Some(error.to_owned());
        }
    }

    pub(super) fn ejecting(&self, letter: char) -> bool {
        self.actions.pending.as_ref().is_some_and(
            |pending| matches!(pending.request, Request::Eject(current) if current == letter),
        )
    }

    pub(super) fn linux_busy(&self, disk: u32, partition: u32) -> bool {
        self.actions.pending.as_ref().is_some_and(|pending| {
            matches!(&pending.request, Request::Linux { target, .. }
                if target.disk.number == disk && target.partition.number == partition)
        })
    }

    pub(super) fn ensure_action_allowed(&self, request: &Request) -> Result<(), String> {
        self.actions.ready()?;
        if self.persistence_pending() && !request.read_only() {
            return Err("Retry saving Linux mount state before another storage change.".into());
        }
        if let Request::Linux { target, .. } = request
            && let Some(record) = self
                .linux_mounts
                .iter()
                .find(|record| record.matches(target))
            && record.distro != target.distro
        {
            return Err(format!(
                "Check or unmount the existing record in {} before using another distribution.",
                record.distro
            ));
        }
        if let Request::Linux { target, operation } = request
            && *operation != LinuxOperation::Check
            && let Some(record) = self
                .linux_mounts
                .iter()
                .find(|record| record.on_disk(&target.disk) && record.uncertain)
        {
            return Err(format!(
                "The Linux mount state for partition {} is unknown. Use Check mount before another change on this disk.",
                record.partition_number
            ));
        }
        if let Some(snapshot) = &self.snap
            && let Some(disk) = snapshot.disks.iter().find(|disk| {
                affects_disk(request, disk, snapshot)
                    && self.linux_mounts.iter().any(|record| record.on_disk(disk))
            })
        {
            return Err(format!(
                "Check and unmount Linux partitions on disk {} before changing or ejecting this disk.",
                disk.number
            ));
        }
        Ok(())
    }

    pub(super) fn start_action(&mut self, request: Request, wake: &Wake) -> Result<(), String> {
        self.start_action_using(request, |request| {
            let work = request.clone();
            tasks::spawn(request.name(), wake, CancelToken::default(), move || {
                perform(&work)
            })
        })
    }

    fn start_action_using(
        &mut self,
        request: Request,
        spawn: impl FnOnce(&Request) -> Result<Task<Report>, TaskError>,
    ) -> Result<(), String> {
        self.ensure_action_allowed(&request)?;
        self.actions.start_using(request, spawn)
    }

    pub(crate) fn saved_mounts(&self) -> Vec<LinuxMount> {
        self.linux_mounts
            .iter()
            .filter(|record| !record.disk_serial.is_empty() || record.uncertain)
            .cloned()
            .collect()
    }

    pub(crate) fn persist_mounts_using(
        &mut self,
        write: impl FnOnce(&Vec<LinuxMount>) -> Result<(), String>,
    ) -> Result<(), String> {
        let result = write(&self.saved_mounts());
        match &result {
            Ok(()) => {
                self.mounts_dirty = false;
                self.mounts_error = None;
            }
            Err(error) => self.mounts_error = Some(error.clone()),
        }
        result
    }

    fn remember_mount(&mut self, record: LinuxMount, target: &LinuxTarget) -> bool {
        if let Some(previous) = self
            .linux_mounts
            .iter_mut()
            .find(|record| record.matches(target))
        {
            if *previous != record {
                *previous = record;
                self.mounts_dirty = true;
            }
            false
        } else {
            self.linux_mounts.push(record);
            self.mounts_dirty = true;
            true
        }
    }

    fn forget_mount(&mut self, target: &LinuxTarget) {
        let before = self.linux_mounts.len();
        self.linux_mounts.retain(|record| !record.matches(target));
        self.mounts_dirty |= before != self.linux_mounts.len();
    }

    pub(super) fn poll_actions(&mut self) -> Option<Update> {
        let (request, outcome) = self.actions.poll()?;
        let mut report = match outcome.result {
            Ok(report) => report,
            Err(error) => Report {
                result: Err(format!(
                    "{error} The storage request did not report its outcome. Its effects are unconfirmed; inspect or rescan before retrying."
                )),
                notices: vec![],
                errors: vec![],
                uncertain: !request.read_only(),
            },
        };
        report
            .errors
            .extend(outcome.exit_error.map(|error| error.to_string()));
        let mut update = Update {
            rescan: !request.read_only() && !matches!(&request, Request::Image(_)),
            ..Update::default()
        };
        match (&request, report.result) {
            (
                Request::Linux {
                    target,
                    operation: LinuxOperation::Mount(_) | LinuxOperation::Remount(_),
                },
                Ok(Effect::Mounted(path, writable)),
            ) => {
                let new = self.remember_mount(LinuxMount::at(target, writable, false), target);
                update.notices.push(format!(
                    "Linux partition mounted {} at {}.",
                    if writable { "read-write" } else { "read-only" },
                    path.display()
                ));
                if new {
                    update.navigate = Some(path);
                }
            }
            (
                Request::Linux {
                    target,
                    operation: LinuxOperation::Unmount,
                },
                Ok(Effect::Unmounted(message)),
            ) => {
                self.forget_mount(target);
                update.notices.push(message);
            }
            (
                Request::Linux {
                    target,
                    operation: LinuxOperation::Check,
                },
                Ok(Effect::Checked(mounted)),
            ) => {
                if let Some(writable) = mounted {
                    self.remember_mount(LinuxMount::at(target, writable, false), target);
                    update.notices.push(format!(
                        "Checked Linux mount: {}.",
                        if writable { "read-write" } else { "read-only" }
                    ));
                } else {
                    self.forget_mount(target);
                    update
                        .notices
                        .push("Checked Linux mount: this partition is not mounted here.".into());
                }
            }
            (
                Request::Eject(_) | Request::Image(_) | Request::Helper(_),
                Ok(Effect::Done(message)),
            ) => {
                update.notices.push(message);
            }
            (_, result) => {
                let error = result.err().unwrap_or_else(|| {
                    report.uncertain = true;
                    "The storage action returned an unexpected outcome. Inspect its effects before retrying.".into()
                });
                if let Request::Linux { target, operation } = &request
                    && (report.uncertain || *operation == LinuxOperation::Check)
                {
                    let writable = self
                        .linux_mounts
                        .iter()
                        .find(|record| record.matches(target))
                        .is_some_and(|record| record.writable);
                    self.remember_mount(LinuxMount::at(target, writable, true), target);
                }
                report.errors.push(error);
            }
        }
        update.notices.extend(report.notices);
        update.failed = !report.errors.is_empty();
        self.actions.error = update
            .failed
            .then(|| format!("{}: {}", request.name(), report.errors.join("\n")));
        update.notices.extend(report.errors);
        Some(update)
    }
}

fn affects_disk(request: &Request, disk: &Disk, snapshot: &Snapshot) -> bool {
    match request {
        Request::Eject(letter) => snapshot
            .locate(*letter)
            .is_some_and(|(mapped, _, _)| mapped.number == disk.number),
        Request::Helper(action) => match action {
            HelperAction::FormatPartition { part, .. }
            | HelperAction::DeletePartition { part }
            | HelperAction::ResizePartition { part, .. } => {
                part.disk.number == disk.number && part.disk.size == disk.size
            }
            HelperAction::CreatePartition { disk: target, .. }
            | HelperAction::InitializeDisk { disk: target } => {
                target.number == disk.number && target.size == disk.size
            }
            HelperAction::AttachLinuxDisk { disk_number }
            | HelperAction::DetachLinuxDisk { disk_number } => *disk_number == disk.number,
            HelperAction::SetMountPoint { volume_path, .. } => {
                snapshot.volumes.iter().any(|volume| {
                    volume.path == *volume_path
                        && volume
                            .extents
                            .iter()
                            .any(|extent| extent.disk == disk.number)
                })
            }
            HelperAction::RemoveMountPoint { mount_point } => {
                snapshot.volumes.iter().any(|volume| {
                    volume.mount_points.contains(mount_point)
                        && volume
                            .extents
                            .iter()
                            .any(|extent| extent.disk == disk.number)
                })
            }
            HelperAction::ReadDriveHealth { .. } => false,
        },
        _ => false,
    }
}

fn perform(request: &Request) -> Report {
    match request {
        Request::Eject(letter) => Report::simple(
            crate::winstorage::eject(*letter)
                .map(|()| Effect::Done(format!("{letter}: can be safely removed."))),
        ),
        Request::Image(path) => Report::image(path, |path| crate::win::shell_verb(path, "mount")),
        Request::Helper(action) => {
            Report::helper(crate::winhelper::perform_detailed(HelperRequest {
                version: HELPER_PROTOCOL_VERSION,
                action: action.clone(),
            }))
        }
        Request::Linux { target, operation } => {
            let LinuxTarget {
                disk,
                partition,
                distro,
            } = target.as_ref();
            match operation {
                LinuxOperation::Mount(writable) => Report::linux(
                    crate::wsl::mount_partition(distro, disk, partition, *writable),
                    |(path, writable)| Effect::Mounted(path, writable),
                ),
                LinuxOperation::Remount(writable) => Report::linux(
                    crate::wsl::remount_partition(distro, disk, partition, *writable),
                    |(path, writable)| Effect::Mounted(path, writable),
                ),
                LinuxOperation::Unmount => Report::linux(
                    crate::wsl::unmount_partition(distro, disk, partition),
                    Effect::Unmounted,
                ),
                LinuxOperation::Check => Report::linux(
                    crate::wsl::check_partition(distro, disk, partition),
                    Effect::Checked,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests;
