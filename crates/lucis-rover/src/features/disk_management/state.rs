//! Feature state and non-rendering logic.

use lucis_rover_core::format::format_size;
use lucis_rover_storage::parttype::PartType;
use lucis_rover_storage::{
    Disk, Partition, Segment, Snapshot,
    helper::{DiskRef, FsChoice, HelperAction, PartRef, label_problem},
};

pub(super) const MIB: u64 = 1 << 20;

pub(super) const GB: f64 = (1u64 << 30) as f64;

pub(crate) const CONFIRM_WORD: &str = "ERASE";

#[derive(Clone, Debug)]
pub(crate) enum DiskOpKind {
    Format {
        part: PartRef,
        name: String,
    },
    Create {
        disk: DiskRef,
        /// Free range, already aligned to 1 MiB.
        offset: u64,
        max: u64,
    },
    Delete {
        part: PartRef,
        name: String,
    },
    Resize {
        part: PartRef,
        name: String,
        /// Bytes in use (can't shrink below), when known.
        used: Option<u64>,
        max: u64,
    },
    Initialize {
        disk: DiskRef,
        title: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct DiskOp {
    pub kind: DiskOpKind,
    pub(super) fs: FsChoice,
    pub(super) label: String,
    pub(super) quick: bool,
    pub(super) size_gb: String,
    pub(super) confirm: String,
    pub(super) error: Option<String>,
}

impl DiskOp {
    pub fn new(kind: DiskOpKind) -> Self {
        let size_gb = match &kind {
            DiskOpKind::Create { max, .. } => gb_text(*max),
            DiskOpKind::Resize { part, .. } => gb_text(part.length),
            _ => String::new(),
        };
        Self {
            kind,
            fs: FsChoice::Ntfs,
            label: String::new(),
            quick: true,
            size_gb,
            confirm: String::new(),
            error: None,
        }
    }

    pub(super) fn erases(&self) -> bool {
        matches!(
            self.kind,
            DiskOpKind::Format { .. } | DiskOpKind::Delete { .. } | DiskOpKind::Initialize { .. }
        )
    }
}

pub(super) fn gb_text(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / GB)
}

/// Parses a size in GB, rounded down to whole MiB.
pub(super) fn parse_gb(text: &str) -> Option<u64> {
    let gb: f64 = text.trim().replace(',', ".").parse().ok()?;
    (gb.is_finite() && gb > 0.0).then(|| ((gb * GB) as u64) / MIB * MIB)
}

pub(crate) fn disk_ref(d: &Disk) -> DiskRef {
    DiskRef {
        number: d.number,
        size: d.size,
        device_id: d.device_id.clone(),
    }
}

pub(crate) fn part_ref(d: &Disk, p: &Partition) -> PartRef {
    PartRef {
        disk: disk_ref(d),
        number: p.number,
        offset: p.offset,
        length: p.length,
    }
}

/// Partitions that mark the disk Windows boots from. Not the Microsoft reserved partition: Windows
/// adds one to every GPT disk it initializes, data disks included.
pub(crate) fn marks_windows_disk(ptype: &PartType) -> bool {
    ptype.is_system() && *ptype != PartType::Gpt(lucis_rover_storage::parttype::GPT_MS_RESERVED)
}

/// The disk Windows runs from: it holds the Windows folder's volume or an EFI/recovery
/// partition. Disk management never touches it.
pub(crate) fn is_windows_disk(snap: &Snapshot, disk: &Disk) -> bool {
    let windows_root = std::env::var("SystemRoot")
        .ok()
        .and_then(|r| r.get(..3).map(str::to_ascii_uppercase))
        .unwrap_or_else(|| r"C:\".into());
    disk.partitions.iter().any(|p| {
        marks_windows_disk(&p.ptype)
            || snap.volume_of(disk, p).is_some_and(|v| {
                v.mount_points
                    .iter()
                    .any(|m| m.to_ascii_uppercase() == windows_root)
            })
    })
}

/// Free space right after partition `i` (for growing it).
pub(crate) fn free_after(disk: &Disk, i: usize) -> u64 {
    let segs = disk.segments();
    segs.iter()
        .position(|s| *s == Segment::Partition(i))
        .and_then(|k| segs.get(k + 1))
        .map_or(0, |s| match s {
            Segment::Free { length, .. } => *length,
            Segment::Partition(_) => 0,
        })
}

/// A free range trimmed to whole MiB, or `None` when too small for a partition.
pub(crate) fn aligned_free(offset: u64, length: u64) -> Option<(u64, u64)> {
    let start = offset.div_ceil(MIB) * MIB;
    let end = (offset + length) / MIB * MIB;
    (end > start && end - start >= 16 * MIB).then(|| (start, end - start))
}

/// Builds the helper request from the dialog, checking what can be checked here.
pub(super) fn request(op: &DiskOp) -> Result<HelperAction, String> {
    let label = op.label.trim().to_owned();
    let check_label = || label_problem(op.fs, &label).map_or(Ok(()), Err);
    Ok(match &op.kind {
        DiskOpKind::Format { part, .. } => {
            check_label()?;
            HelperAction::FormatPartition {
                part: part.clone(),
                fs: op.fs,
                label,
                quick: op.quick,
            }
        }
        DiskOpKind::Create { disk, offset, max } => {
            check_label()?;
            let size = parse_gb(&op.size_gb)
                .ok_or("Enter the size in GB.")?
                .min(*max);
            if size < 16 * MIB {
                return Err("A new partition needs at least 16 MB.".into());
            }
            if op.fs.max_size().is_some_and(|m| size > m) {
                return Err("Windows formats FAT32 only up to 32 GB. Choose exFAT or NTFS.".into());
            }
            HelperAction::CreatePartition {
                disk: disk.clone(),
                offset: *offset,
                size,
                fs: op.fs,
                label,
            }
        }
        DiskOpKind::Delete { part, .. } => HelperAction::DeletePartition { part: part.clone() },
        DiskOpKind::Resize {
            part, used, max, ..
        } => {
            let new_length = parse_gb(&op.size_gb).ok_or("Enter the size in GB.")?;
            if new_length > *max {
                return Err(format!("It can grow to {} at the most.", format_size(*max)));
            }
            if used.is_some_and(|u| new_length <= u) {
                return Err("That's smaller than the files on it.".into());
            }
            if new_length == part.length {
                return Err("That's its current size.".into());
            }
            HelperAction::ResizePartition {
                part: part.clone(),
                new_length,
            }
        }
        DiskOpKind::Initialize { disk, .. } => HelperAction::InitializeDisk { disk: disk.clone() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part() -> PartRef {
        PartRef {
            disk: DiskRef {
                number: 1,
                size: 1 << 40,
                device_id: "TEST\\DISK1".into(),
            },
            number: 1,
            offset: MIB,
            length: 10 << 30,
        }
    }

    fn disk_with(types: &[PartType]) -> Disk {
        Disk {
            number: 1,
            device_id: "TEST\\DISK1".into(),
            model: String::new(),
            serial: String::new(),
            bus: lucis_rover_storage::BusKind::FileBacked,
            media: lucis_rover_storage::MediaKind::Unknown,
            removable: false,
            size: 1 << 30,
            sector_size: 512,
            style: lucis_rover_storage::PartitionStyle::Gpt,
            usable: (MIB, 1 << 30),
            partitions: types
                .iter()
                .enumerate()
                .map(|(i, ptype)| Partition {
                    number: i as u32 + 1,
                    offset: (i as u64 + 1) * 16 * MIB,
                    length: 16 * MIB,
                    ptype: *ptype,
                    name: String::new(),
                    probed: None,
                })
                .collect(),
            health: lucis_rover_storage::Health::Unknown,
            image: None,
        }
    }

    #[test]
    fn a_freshly_initialized_data_disk_is_not_the_windows_disk() {
        use lucis_rover_storage::parttype::{GPT_EFI_SYSTEM, GPT_MS_RESERVED, GPT_WIN_RECOVERY};
        let snap = Snapshot::default();
        // What Initialize-Disk -PartitionStyle GPT leaves: one Microsoft reserved partition.
        assert!(!is_windows_disk(
            &snap,
            &disk_with(&[PartType::Gpt(GPT_MS_RESERVED)])
        ));
        assert!(is_windows_disk(
            &snap,
            &disk_with(&[PartType::Gpt(GPT_EFI_SYSTEM)])
        ));
        assert!(is_windows_disk(
            &snap,
            &disk_with(&[PartType::Gpt(GPT_WIN_RECOVERY)])
        ));
        assert!(is_windows_disk(&snap, &disk_with(&[PartType::Mbr(0x27)])));
    }

    #[test]
    fn sizes_and_free_ranges_are_whole_mebibytes() {
        assert_eq!(parse_gb("1"), Some(1 << 30));
        assert_eq!(parse_gb("0,5"), Some(512 * MIB));
        assert_eq!(parse_gb("-1"), None);
        assert_eq!(parse_gb("abc"), None);
        assert_eq!(aligned_free(17_408, 100 * MIB), Some((MIB, 99 * MIB)));
        assert_eq!(aligned_free(0, 8 * MIB), None);
    }

    #[test]
    fn requests_are_checked_before_asking_for_admin() {
        let mut op = DiskOp::new(DiskOpKind::Resize {
            part: part(),
            name: "D:".into(),
            used: Some(4 << 30),
            max: 20 << 30,
        });
        op.size_gb = "3".into();
        assert!(request(&op).unwrap_err().contains("smaller"));
        op.size_gb = "30".into();
        assert!(request(&op).is_err());
        op.size_gb = "15".into();
        assert_eq!(
            request(&op).unwrap(),
            HelperAction::ResizePartition {
                part: part(),
                new_length: 15 << 30
            }
        );
        let mut create = DiskOp::new(DiskOpKind::Create {
            disk: part().disk,
            offset: MIB,
            max: 64 << 30,
        });
        create.fs = FsChoice::Fat32;
        assert!(request(&create).unwrap_err().contains("FAT32"));
        create.fs = FsChoice::ExFat;
        create.label = "way too long for exfat".into();
        assert!(request(&create).is_err());
        let format = DiskOp::new(DiskOpKind::Format {
            part: part(),
            name: "D:".into(),
        });
        assert!(format.erases());
    }
}
