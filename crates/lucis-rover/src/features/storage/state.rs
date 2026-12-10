//! Feature state and non-rendering logic.

use lucis_rover_storage::{BusKind, Disk, Partition, PartitionStyle, Snapshot, Volume};
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Storage {
    pub snap: Option<Snapshot>,
    pub(super) inventory: super::inventory::Inventory,
    pub(super) actions: super::actions::Actions,
    pub open: bool,
    pub(super) wsl_distros: Vec<String>,
    pub(super) wsl_error: Option<String>,
    pub(super) selected_distro: Option<String>,
    pub(super) linux_mounts: Vec<LinuxMount>,
    pub(super) mounts_dirty: bool,
    pub(super) mounts_error: Option<String>,
    pub(super) rescan_at: Option<Instant>,
    pub(super) selected: Option<(u32, usize)>,
    pub(super) dialog: Option<StorageDialog>,
    /// Disk management is switched on (mirrors `settings.disk_management`).
    pub(super) manage: bool,
    pub(super) disk_op: Option<crate::features::disk_management::state::DiskOp>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinuxMount {
    pub(super) disk_number: u32,
    pub(super) disk_size: u64,
    pub(super) disk_serial: String,
    pub(super) partition_number: u32,
    pub(super) distro: String,
    #[serde(default)]
    pub(super) writable: bool,
    #[serde(default)]
    pub(super) uncertain: bool,
}

#[derive(Clone)]
pub(super) enum StorageDialog {
    AddMountPoint {
        volume: String,
        letter: char,
        folder: String,
        use_folder: bool,
    },
    RemoveMountPoint(String),
    LinuxWritable {
        disk: Box<Disk>,
        partition: Box<Partition>,
        distro: String,
        remount: bool,
    },
}

pub(super) fn ejectable_disk(d: &Disk) -> bool {
    d.removable
        || matches!(
            d.bus,
            BusKind::Usb | BusKind::FileBacked | BusKind::Sd | BusKind::Mmc
        )
}

pub(super) fn volume_name(v: &Volume) -> String {
    let label = if v.label.is_empty() {
        "Volume"
    } else {
        v.label.as_str()
    };
    match v.letter() {
        Some(l) => format!("{l}: {label}"),
        None => label.to_string(),
    }
}

pub(super) fn status(
    snap: &Snapshot,
    disk: &Disk,
    part: &Partition,
    vol: Option<&Volume>,
) -> String {
    let linux = part.ptype.is_linux() || part.probed.as_ref().is_some_and(|f| f.kind.is_linux());
    match vol {
        _ if linux => "Linux — Windows can't open it directly".into(),
        Some(v) if v.fs.is_none() => "Unformatted or unrecognized".into(),
        Some(v) if v.mount_points.is_empty() && part.ptype.is_system() => "System (hidden)".into(),
        Some(v) if v.mount_points.is_empty() => "No drive letter".into(),
        Some(v) => {
            let mut s = v.mount_points.join("  ");
            if let Some(letter) = v.letter()
                && snap
                    .volumes
                    .iter()
                    .any(|o| o.path != v.path && o.letter() == Some(letter))
            {
                s.push_str(" (duplicate)");
            }
            s
        }
        None if part.ptype.is_system() => "System (hidden)".into(),
        None if disk.style == PartitionStyle::Raw => "Not initialized".into(),
        None if disk.style == PartitionStyle::Unknown => "Layout unavailable".into(),
        None => "Not mounted".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_storage::{DriveType, Extent, FsKind, Health, MediaKind, parttype::PartType};

    #[test]
    fn folder_mounts_do_not_look_like_duplicate_drive_letters() {
        let disk = Disk {
            number: 0,
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Nvme,
            media: MediaKind::Unknown,
            removable: false,
            size: 1024,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (0, 1024),
            partitions: Vec::new(),
            health: Health::Unknown,
            image: None,
        };
        let part = Partition {
            number: 1,
            offset: 0,
            length: 1,
            ptype: PartType::Mbr(0x07),
            name: String::new(),
            probed: None,
        };
        let volume = |path: &str, mount_points: Vec<String>| Volume {
            path: path.into(),
            mount_points,
            label: String::new(),
            fs: Some(FsKind::Ntfs),
            space: None,
            extents: vec![Extent {
                disk: 0,
                offset: 0,
                length: 1,
            }],
            drive_type: DriveType::Fixed,
        };
        let folder_mount = volume(r"\\?\Volume{one}\", vec![r"C:\Mounts\data\".into()]);
        let unmounted = volume(r"\\?\Volume{two}\", Vec::new());
        let snap = Snapshot {
            disks: vec![disk.clone()],
            volumes: vec![folder_mount.clone(), unmounted],
            mappings: Vec::new(),
            diagnostics: Vec::new(),
        };

        assert_eq!(
            status(&snap, &disk, &part, Some(&folder_mount)),
            r"C:\Mounts\data\"
        );
    }
}
