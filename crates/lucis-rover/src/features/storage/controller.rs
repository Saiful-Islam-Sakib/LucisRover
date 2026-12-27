use super::{
    state::*,
    view::{self, Action, DriveLook, available_letters, disk_icon, health_text},
};
use lucis_rover_storage::{DriveType, Health, MappingKind};
use std::time::{Duration, Instant};

const DEVICE_SETTLE: Duration = Duration::from_millis(700);

use super::actions::{LinuxOperation, LinuxTarget, Request};
use crate::app::{App, Mutation};
use lucis_rover_storage::{Disk, Partition, helper::HelperAction};
use std::path::{Path, PathBuf};

impl App {
    pub(crate) fn load_storage(&mut self) {
        let notices = self
            .features
            .storage
            .refresh_inventory(&crate::ui::repaint::wake(&self.ctx));
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }

    fn storage_action_allowed(&self, request: &Request) -> Result<(), String> {
        if let Some(reason) = self.mutation_reason(Mutation::Storage) {
            return Err(reason.into());
        }
        self.features.storage.ensure_action_allowed(request)
    }

    fn start_storage_request(&mut self, request: Request) -> Result<(), String> {
        self.storage_action_allowed(&request)?;
        self.features
            .storage
            .start_action(request, &crate::ui::repaint::wake(&self.ctx))
    }

    pub(crate) fn start_storage_helper(&mut self, action: HelperAction) -> Result<(), String> {
        self.start_storage_request(Request::Helper(action))
    }

    pub(super) fn start_linux_mount(
        &mut self,
        disk: Disk,
        partition: Partition,
        distro: String,
        writable: bool,
        remount: bool,
    ) {
        let operation = if remount {
            LinuxOperation::Remount(writable)
        } else {
            LinuxOperation::Mount(writable)
        };
        self.start_linux_request(disk, partition, distro, operation);
    }

    pub(super) fn start_linux_unmount(&mut self, disk: Disk, partition: Partition, distro: String) {
        self.start_linux_request(disk, partition, distro, LinuxOperation::Unmount);
    }

    /// After a scan, quietly re-checks one remembered Linux mount at a time.
    pub(crate) fn recheck_linux_mounts(&mut self) {
        let Some(target) = self.features.storage.next_recheck() else {
            return;
        };
        let request = Request::Linux {
            target: Box::new(target),
            operation: LinuxOperation::Check,
        };
        // A refused read-only check (closing, another change) just waits for the next scan.
        if self.start_storage_request(request).is_ok() {
            self.features.storage.quiet_check = true;
        }
    }

    pub(super) fn check_linux_mount(&mut self, disk: Disk, partition: Partition, distro: String) {
        self.start_linux_request(disk, partition, distro, LinuxOperation::Check);
    }

    fn start_linux_request(
        &mut self,
        disk: Disk,
        partition: Partition,
        distro: String,
        operation: LinuxOperation,
    ) {
        let request = Request::Linux {
            target: Box::new(LinuxTarget {
                disk,
                partition,
                distro,
            }),
            operation,
        };
        if let Err(error) = self.start_storage_request(request) {
            self.notify(error);
        }
    }

    /// Releases our folder watchers before dispatching an accepted eject.
    pub(crate) fn eject_drive(&mut self, letter: char) {
        if !self
            .drive_look(letter, crate::win::DriveKind::Unknown)
            .ejectable
        {
            self.notify(format!("{letter}: is not a removable or ejectable device."));
            return;
        }
        let target = match crate::winstorage::eject_target(letter) {
            Ok(target) => target,
            Err(error) => {
                self.notify(error);
                return;
            }
        };
        let request = Request::Eject(target);
        if let Err(error) = self.storage_action_allowed(&request) {
            self.notify(error);
            return;
        }
        let on_drive = |path: &Path| {
            path.to_str()
                .and_then(|path| path.chars().next())
                .is_some_and(|first| first.eq_ignore_ascii_case(&letter))
                && path
                    .to_str()
                    .is_some_and(|path| path.get(1..2) == Some(":"))
        };
        let home = dirs::home_dir()
            .map(crate::win::long_path)
            .unwrap_or_else(|| r"C:\".into());
        let mut moved = 0;
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                if tab.path().is_some_and(on_drive) {
                    tab.pane.navigate(home.clone());
                    tab.watch.release();
                    moved += 1;
                }
            }
        }
        if moved > 0 {
            self.notify(format!(
                "Moved {moved} tab(s) off {letter}: so it can be ejected."
            ));
        }
        if let Err(error) = self
            .features
            .storage
            .start_action(request, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(crate) fn mount_image(&mut self, path: PathBuf) {
        if let Err(error) = self.start_storage_request(Request::Image(path)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_storage_actions(&mut self) -> Vec<String> {
        let Some(mut update) = self.features.storage.poll_actions() else {
            return vec![];
        };
        if let Err(error) = self.save_linux_mounts() {
            update.failed = true;
            update.notices.push(error);
        }
        if update.rescan && self.features.storage.changed_inventory() {
            self.rescan_devices();
        }
        if let Some(path) = update.navigate
            && !self.features.ops.quitting
            && !self.features.ops.confirm_quit
        {
            self.navigate(self.navigation.active, path);
        }
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a storage request or its saved state failed. Inspect its outcome before retrying or closing.".into()
            );
        }
        update.notices
    }
}

impl App {
    pub(crate) fn rescan_devices(&mut self) {
        self.load_places();
        self.load_storage();
    }

    /// Rescans drives shortly after Windows reports a device arriving or leaving.
    pub(crate) fn watch_devices(&mut self, ctx: &egui::Context) {
        if crate::keyhook::take_device_change() {
            self.features.storage.rescan_at = Some(Instant::now() + DEVICE_SETTLE);
        }
        if let Some(at) = self.features.storage.rescan_at {
            let now = Instant::now();
            if now >= at {
                self.features.storage.rescan_at = None;
                self.rescan_devices();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    pub(crate) fn drive_look(&self, letter: char, kind: crate::win::DriveKind) -> DriveLook {
        use crate::win::DriveKind as K;
        let mut look = DriveLook {
            icon: match kind {
                K::Optical => "💿",
                K::Network => "🌐",
                K::Removable => "🔌",
                _ => "💾",
            },
            alias_of: None,
            network: None,
            ejectable: matches!(kind, K::Removable | K::Optical),
            ejecting: self.features.storage.ejecting(letter),
            detail: None,
        };
        let Some(snap) = &self.features.storage.snap else {
            return look;
        };
        if let Some(m) = snap.mapping(letter) {
            match m.kind {
                MappingKind::Subst => {
                    look.icon = "↪";
                    look.alias_of = Some(m.target.to_string_lossy().into_owned());
                    look.ejectable = false;
                }
                MappingKind::Network => {
                    look.network = Some(m.target.to_string_lossy().into_owned())
                }
            }
            return look;
        }
        if let Some((disk, _, vol)) = snap.locate(letter) {
            look.icon = disk_icon(disk);
            look.ejectable = ejectable_disk(disk);
            let mut d = format!("{} · {}", disk.title(), disk.bus.name());
            if let Some(fs) = &vol.fs {
                d = format!("{} · {d}", fs.name());
            }
            if disk.health != Health::Healthy && disk.health != Health::Unknown {
                d.push_str(&format!(" · {}", health_text(disk.health).0));
            }
            look.detail = Some(d);
        } else if let Some(v) = snap.volumes.iter().find(|v| v.letter() == Some(letter))
            && v.drive_type == DriveType::Optical
        {
            look.ejectable = true;
        }
        look
    }

    /// Ejects the drive of the active pane's folder (command palette).
    pub(crate) fn eject_current(&mut self) {
        let letter = self
            .current(self.navigation.active)
            .and_then(|p| p.to_str().map(str::to_owned))
            .filter(|s| s.get(1..2) == Some(":"))
            .and_then(|s| s.chars().next())
            .map(|c| c.to_ascii_uppercase());
        match letter {
            Some(l) => self.eject_drive(l),
            None => self.notify("This folder isn't on a drive that can be ejected."),
        }
    }

    pub(crate) fn open_storage(&mut self) {
        self.features.storage.open = true;
        if self.features.storage.snap.is_none() {
            self.load_storage();
        }
    }

    pub(crate) fn storage_window(&mut self, ctx: &egui::Context) {
        let Some(actions) = view::show(
            ctx,
            &mut self.features.storage,
            &mut self.preferences.settings.disk_management,
        ) else {
            return;
        };
        for a in actions {
            match a {
                Action::Open(p) => self.navigate(self.navigation.active, p),
                Action::Eject(l) => self.eject_drive(l),
                Action::Rescan => self.rescan_devices(),
                Action::Select(d, i) => self.features.storage.selected = Some((d, i)),
                Action::Health(disk, title) => self.open_drive_health(disk, title),
                Action::DiskOp(kind) => {
                    self.features.storage.disk_op = Some(crate::diskmgmt_ui::DiskOp::new(kind));
                }
                Action::AddMountPoint(volume) => {
                    let letter = self
                        .features
                        .storage
                        .snap
                        .as_ref()
                        .and_then(available_letters)
                        .and_then(|letters| letters.first().copied())
                        .unwrap_or('D');
                    self.features.storage.dialog = Some(StorageDialog::AddMountPoint {
                        volume,
                        letter,
                        folder: r"C:\Mounts\NewVolume\".into(),
                        use_folder: false,
                    });
                }
                Action::RemoveMountPoint {
                    volume_path,
                    mount_point,
                } => {
                    self.features.storage.dialog = Some(StorageDialog::RemoveMountPoint {
                        volume_path,
                        mount_point,
                    });
                }
                Action::MountLinux(disk, partition, distro, writable) => {
                    self.start_linux_mount(disk, partition, distro, writable, false);
                }
                Action::RemountLinux(disk, partition, distro, writable) => {
                    self.start_linux_mount(disk, partition, distro, writable, true);
                }
                Action::ConfirmWritable(disk, partition, distro, remount) => {
                    self.features.storage.dialog = Some(StorageDialog::LinuxWritable {
                        disk: Box::new(disk),
                        partition: Box::new(partition),
                        distro,
                        remount,
                    });
                }
                Action::UnmountLinux(disk, partition, distro) => {
                    self.start_linux_unmount(disk, partition, distro);
                }
                Action::CheckLinux(disk, partition, distro) => {
                    self.check_linux_mount(disk, partition, distro);
                }
                Action::RetrySave => {
                    if let Err(error) = self.retry_linux_mounts() {
                        self.notify(error);
                    }
                }
                Action::ForgetLinux(record) => {
                    if let Err(error) = self
                        .features
                        .storage
                        .forget_linux_record(&record)
                        .and_then(|()| self.save_linux_mounts())
                    {
                        self.notify(error);
                    }
                }
            }
        }
        self.storage_dialog(ctx);
        if let Some(mut op) = self.features.storage.disk_op.take()
            && self.disk_op_dialog(ctx, &mut op)
        {
            self.features.storage.disk_op = Some(op);
        }
    }

    fn storage_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.features.storage.dialog.clone() else {
            return;
        };

        let view::DialogOutcome {
            open,
            request,
            linux_write,
        } = view::dialog(ctx, &mut dialog, self.features.storage.snap.as_ref());
        if let Some((disk, partition, distro, remount)) = linux_write {
            self.start_linux_mount(*disk, *partition, distro, true, remount);
        }
        self.features.storage.dialog = if let Some(action) = request {
            match self.start_storage_helper(action) {
                Ok(()) => None,
                Err(error) => {
                    self.notify(error);
                    Some(dialog)
                }
            }
        } else {
            open.then_some(dialog)
        };
    }
}
