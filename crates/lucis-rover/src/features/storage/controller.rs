use super::actions::{LinuxOperation, LinuxTarget, Request};
use crate::app::App;
use lucis_rover_storage::{Disk, Partition, helper::HelperAction};
use std::path::{Path, PathBuf};

impl App {
    pub(crate) fn restore_linux_mounts(&mut self) -> Result<(), String> {
        let Some(contents) = crate::session::Session::read_config("linux-mounts.json") else {
            return Ok(());
        };
        self.features.storage.restore_mounts(&contents)
    }

    pub(crate) fn save_linux_mounts(&mut self) -> Result<(), String> {
        self.features.storage.persist_mounts_using(|contents| {
            crate::session::Session::write_config("linux-mounts.json", contents)
                .map_err(|error| format!("Couldn't save Linux mount state: {error}"))
        })
    }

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
        if let Some(reason) = self.features.ops.mutation_block_reason() {
            return Err(reason.into());
        }
        if self.features.ops.busy()
            || self.features.props.is_editing()
            || self.file_diff_saving()
            || self.features.archive.opening()
            || self.features.network.connections_running()
            || self.features.plugins.actions_running()
            || self.services.components.installing()
            || self.features.cloud.configuration_running()
        {
            return Err("Wait for file operations, Properties changes, saves, archive opens, network/cloud requests, plugin actions and component installations before a storage action.".into());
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
        let request = Request::Eject(letter);
        if let Err(error) = self.storage_action_allowed(&request) {
            self.notify(error);
            return;
        }
        if !self
            .drive_look(letter, crate::win::DriveKind::Unknown)
            .ejectable
        {
            self.notify(format!("{letter}: is not a removable or ejectable device."));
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
