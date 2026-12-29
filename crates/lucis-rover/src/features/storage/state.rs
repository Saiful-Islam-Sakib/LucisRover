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
    /// Remembered Linux mounts to re-check after a scan: a stopped WSL drops them silently.
    pub(super) recheck: Vec<LinuxMount>,
    /// The running Linux check was started by a scan, so a confirmed mount needs no notice.
    pub(super) quiet_check: bool,
}

/// Windows saving at once keep each other's Linux mounts: one per disk and partition.
pub(crate) const MOUNT_ITEMS: crate::services::stores::json::ItemKeys = &[(
    "",
    &[
        "disk_number",
        "disk_serial",
        "disk_device_id",
        "partition_number",
    ],
)];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinuxMount {
    pub(super) disk_number: u32,
    pub(super) disk_size: u64,
    pub(super) disk_serial: String,
    #[serde(default)]
    pub(super) disk_device_id: String,
    pub(super) partition_number: u32,
    #[serde(default)]
    pub(super) partition_offset: u64,
    #[serde(default)]
    pub(super) partition_length: u64,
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
    RemoveMountPoint {
        volume_path: String,
        mount_point: String,
    },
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

pub(super) fn disk_change_block(snap: &Snapshot, disk: &Disk) -> Option<&'static str> {
    if snap.volume_map_incomplete {
        Some(
            "Disk changes are paused because Windows didn't report every volume's location. Rescan to retry.",
        )
    } else if disk.device_id.is_empty() {
        Some("Windows couldn't identify this physical disk. Rescan before changing storage.")
    } else if crate::diskmgmt_ui::is_windows_disk(snap, disk) {
        Some("Windows runs from this disk, so it can't be changed here.")
    } else {
        None
    }
}

pub(super) fn linux_mount_block(
    snap: &Snapshot,
    disk: &Disk,
    partition: &Partition,
) -> Option<&'static str> {
    if snap.volume_map_incomplete {
        return Some("Windows didn't report every volume's location. Rescan before mounting.");
    }
    if disk.device_id.is_empty() {
        return Some("Windows couldn't identify this physical disk. Rescan before mounting.");
    }
    if partition
        .probed
        .as_ref()
        .is_some_and(|fs| !fs.kind.mountable_in_wsl())
    {
        return Some("This Linux partition is a container, swap, or unsupported filesystem.");
    }
    if disk.removable || matches!(disk.bus, BusKind::Usb | BusKind::Sd | BusKind::Mmc) {
        return Some("WSL disk mounting does not support USB/SD removable devices.");
    }
    if disk
        .partitions
        .iter()
        .any(|part| crate::diskmgmt_ui::marks_windows_disk(&part.ptype))
    {
        return Some("A disk containing a Windows system partition is protected.");
    }
    if snap.volumes.iter().any(|volume| {
        !volume.mount_points.is_empty()
            && volume
                .extents
                .iter()
                .any(|extent| extent.disk == disk.number)
    }) {
        return Some("This disk has a Windows-mounted volume. Unmount it in Windows first.");
    }
    None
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
            device_id: "TEST\\DISK0".into(),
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
            volume_map_incomplete: false,
        };

        assert_eq!(
            status(&snap, &disk, &part, Some(&folder_mount)),
            r"C:\Mounts\data\"
        );
    }

    #[test]
    fn incomplete_volume_maps_pause_disk_changes_and_linux_mounts() {
        let linux = Partition {
            number: 1,
            offset: 1 << 20,
            length: 1 << 30,
            ptype: PartType::Gpt(lucis_rover_storage::parttype::GPT_LINUX_FS),
            name: String::new(),
            probed: None,
        };
        let disk = Disk {
            number: 4,
            device_id: "TEST\\DISK4".into(),
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Sata,
            media: MediaKind::Ssd,
            removable: false,
            size: 2 << 30,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (1 << 20, 2 << 30),
            partitions: vec![linux.clone()],
            health: Health::Unknown,
            image: None,
        };
        let mut snap = Snapshot {
            disks: vec![disk.clone()],
            ..Snapshot::default()
        };
        assert!(disk_change_block(&snap, &disk).is_none());
        assert!(linux_mount_block(&snap, &disk, &linux).is_none());
        snap.volume_map_incomplete = true;
        assert!(disk_change_block(&snap, &disk).unwrap().contains("Rescan"));
        assert!(
            linux_mount_block(&snap, &disk, &linux)
                .unwrap()
                .contains("Rescan")
        );
    }

    #[test]
    fn missing_physical_identity_blocks_disk_changes_and_linux_mounts() {
        let mut disk = Disk {
            number: 4,
            device_id: String::new(),
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Sata,
            media: MediaKind::Ssd,
            removable: false,
            size: 2 << 30,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (1 << 20, 2 << 30),
            partitions: Vec::new(),
            health: Health::Unknown,
            image: None,
        };
        let snapshot = Snapshot::default();
        let partition = Partition {
            number: 1,
            offset: 1 << 20,
            length: 1 << 30,
            ptype: PartType::Gpt(lucis_rover_storage::parttype::GPT_LINUX_FS),
            name: String::new(),
            probed: None,
        };
        assert!(disk_change_block(&snapshot, &disk).is_some());
        assert!(linux_mount_block(&snapshot, &disk, &partition).is_some());
        disk.device_id = "TEST\\DISK4".into();
        assert!(disk_change_block(&snapshot, &disk).is_none());
    }
}
