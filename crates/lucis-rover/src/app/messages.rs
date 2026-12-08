//! Typed worker replies and frame-time result routing.

use super::App;
use std::path::PathBuf;

pub(crate) enum Msg {
    Notice(String),
    Storage(Box<lucis_rover_storage::Snapshot>),
    Ejected(char, Result<(), String>),
    StorageOperation(Result<String, String>),
    /// Disk number, the report, and whether it came from the elevated helper.
    DriveHealth(
        u32,
        Result<lucis_rover_storage::smart::SmartReport, String>,
        bool,
    ),
    WslDistros(Result<Vec<String>, String>),
    LinuxMounted(
        lucis_rover_storage::Disk,
        lucis_rover_storage::Partition,
        String,
        Result<(PathBuf, bool), String>,
    ),
    LinuxUnmounted(
        lucis_rover_storage::Disk,
        lucis_rover_storage::Partition,
        String,
        Result<String, String>,
    ),
    Network(crate::network_ui::NetMsg),
    /// A plugin action finished.
    PluginDone(Box<crate::plugins_ui::PluginDone>),
}

impl App {
    // ---- per-frame work ---------------------------------------------------------

    pub(super) fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Notice(n) => self.notify(n),
                Msg::PluginDone(d) => self.plugin_done(*d),
                Msg::Storage(s) => self.storage_loaded(*s),
                Msg::Ejected(letter, result) => self.ejected(letter, result),
                Msg::StorageOperation(result) => match result {
                    Ok(message) => {
                        self.notify(message);
                        self.rescan_devices();
                    }
                    Err(error) => self.notify(error),
                },
                Msg::DriveHealth(disk, result, admin) => {
                    self.drive_health_loaded(disk, result, admin)
                }
                Msg::WslDistros(result) => self.wsl_distros_loaded(result),
                Msg::LinuxMounted(disk, partition, distro, result) => {
                    self.linux_mounted(disk, partition, distro, result)
                }
                Msg::LinuxUnmounted(disk, partition, distro, result) => {
                    self.linux_unmounted(disk, partition, distro, result)
                }
                Msg::Network(m) => self.network_msg(m),
            }
        }
    }
}
