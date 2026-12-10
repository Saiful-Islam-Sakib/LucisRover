//! Snapshot of the machine's storage: physical/virtual disks, their partitions, mounted
//! volumes and drive-letter mappings.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::{FsInfo, FsKind, parttype::PartType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BusKind {
    Usb,
    Sata,
    Ata,
    Nvme,
    Scsi,
    Sas,
    Raid,
    Sd,
    Mmc,
    /// VHD/VHDX/ISO attached by Windows.
    FileBacked,
    Virtual,
    Spaces,
    Other,
}

impl BusKind {
    pub fn name(self) -> &'static str {
        match self {
            BusKind::Usb => "USB",
            BusKind::Sata => "SATA",
            BusKind::Ata => "ATA",
            BusKind::Nvme => "NVMe",
            BusKind::Scsi => "SCSI",
            BusKind::Sas => "SAS",
            BusKind::Raid => "RAID",
            BusKind::Sd => "SD card",
            BusKind::Mmc => "MMC",
            BusKind::FileBacked => "Disk image",
            BusKind::Virtual => "Virtual",
            BusKind::Spaces => "Storage Spaces",
            BusKind::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Hdd,
    Ssd,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Health {
    Healthy,
    Warning,
    Unhealthy,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartitionStyle {
    Mbr,
    Gpt,
    /// Uninitialised, or a filesystem written straight onto the disk ("superfloppy").
    Raw,
    /// Windows didn't return a usable layout. This is not evidence of an uninitialized disk.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partition {
    /// 1-based number as Windows counts it (`\\?\GLOBALROOT\Device\HarddiskN\PartitionM`).
    pub number: u32,
    pub offset: u64,
    pub length: u64,
    pub ptype: PartType,
    /// GPT partition name (often empty).
    pub name: String,
    /// Filesystem found by reading the partition's first sectors (needs admin, so often `None`).
    pub probed: Option<FsInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub number: u32,
    /// Present-device PnP instance identifier, used to reject stale disk numbers.
    #[serde(default)]
    pub device_id: String,
    pub model: String,
    pub serial: String,
    pub bus: BusKind,
    pub media: MediaKind,
    pub removable: bool,
    pub size: u64,
    pub sector_size: u32,
    pub style: PartitionStyle,
    /// Byte range partitions may occupy (excludes MBR/GPT structures).
    pub usable: (u64, u64),
    pub partitions: Vec<Partition>,
    pub health: Health,
    /// Backing file for attached VHD/VHDX/ISO images.
    pub image: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveType {
    Fixed,
    Removable,
    Optical,
    Network,
    Ram,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extent {
    pub disk: u32,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    /// `\\?\Volume{GUID}\`
    pub path: String,
    /// Drive letters (`D:\`) and folder mount points (`C:\mnt\data\`).
    pub mount_points: Vec<String>,
    pub label: String,
    pub fs: Option<FsKind>,
    /// `(free, total)` bytes, when mounted and readable.
    pub space: Option<(u64, u64)>,
    pub extents: Vec<Extent>,
    pub drive_type: DriveType,
}

impl Volume {
    pub fn letter(&self) -> Option<char> {
        self.mount_points.iter().find_map(|m| {
            let b = m.as_bytes();
            (b.len() <= 3 && b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
                .then(|| (b[0] as char).to_ascii_uppercase())
        })
    }

    /// Folder mount points (everything that isn't a bare drive root).
    pub fn folder_mounts(&self) -> impl Iterator<Item = &str> {
        self.mount_points
            .iter()
            .map(String::as_str)
            .filter(|m| m.len() > 3)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MappingKind {
    /// `subst X: C:\some\folder`
    Subst,
    /// Mapped network share.
    Network,
}

/// A drive letter that points at a folder or share instead of a volume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub letter: char,
    #[serde(with = "lucis_rover_core::path_serde")]
    pub target: PathBuf,
    pub kind: MappingKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub mappings: Vec<Mapping>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<crate::ReadIssue>,
    /// Some volume locations or mount points couldn't be read. Absent volumes are then not
    /// evidence that a partition is unused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume_map_incomplete: bool,
}

/// A slice of a disk's partition bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    Partition(usize),
    Free { offset: u64, length: u64 },
}

/// Gaps up to this size are alignment padding, not usable free space.
const MIN_FREE: u64 = 1 << 20;

impl Disk {
    /// Partitions (by index into `partitions`) and unallocated gaps, in disk order.
    /// MBR extended containers are skipped; their logical partitions are listed instead.
    pub fn segments(&self) -> Vec<Segment> {
        let mut parts: Vec<usize> = (0..self.partitions.len())
            .filter(|&i| {
                let p = &self.partitions[i];
                p.length > 0 && !p.ptype.is_extended()
            })
            .collect();
        parts.sort_by_key(|&i| self.partitions[i].offset);
        let (start, end) = self.usable;
        let mut out = Vec::new();
        let mut cursor = start;
        let gap = |from: u64, to: u64, out: &mut Vec<Segment>| {
            if to > from && to - from > MIN_FREE {
                out.push(Segment::Free {
                    offset: from,
                    length: to - from,
                });
            }
        };
        for i in parts {
            let p = &self.partitions[i];
            if self.style != PartitionStyle::Unknown {
                gap(cursor, p.offset, &mut out);
            }
            out.push(Segment::Partition(i));
            cursor = cursor.max(p.offset + p.length);
        }
        // Without a confirmed layout, unlisted space may still be allocated.
        if self.style != PartitionStyle::Unknown {
            gap(cursor, end, &mut out);
        }
        out
    }

    pub fn unallocated(&self) -> u64 {
        self.segments()
            .iter()
            .map(|s| match s {
                Segment::Free { length, .. } => *length,
                Segment::Partition(_) => 0,
            })
            .sum()
    }

    pub fn title(&self) -> String {
        let model = if self.model.is_empty() {
            "Disk"
        } else {
            self.model.as_str()
        };
        format!("Disk {} — {model}", self.number)
    }
}

impl Snapshot {
    /// The volume that lives on `disk`'s `part` (matched by extent).
    pub fn volume_of(&self, disk: &Disk, part: &Partition) -> Option<&Volume> {
        self.volumes.iter().find(|v| {
            v.extents.iter().any(|e| {
                e.disk == disk.number && e.offset == part.offset && e.length == part.length
            })
        })
    }

    /// Disk and partition backing a drive letter (first extent for spanned volumes).
    pub fn locate(&self, letter: char) -> Option<(&Disk, Option<&Partition>, &Volume)> {
        let v = self.volumes.iter().find(|v| v.letter() == Some(letter))?;
        let e = v.extents.first()?;
        let d = self.disks.iter().find(|d| d.number == e.disk)?;
        let p = d.partitions.iter().find(|p| p.offset == e.offset);
        Some((d, p, v))
    }

    pub fn mapping(&self, letter: char) -> Option<&Mapping> {
        self.mappings.iter().find(|m| m.letter == letter)
    }

    /// Best description of a partition's content: the probed filesystem, then the mounted
    /// volume's filesystem, then the partition type.
    pub fn describe(&self, disk: &Disk, part: &Partition) -> String {
        if let Some(fs) = &part.probed {
            return fs.kind.name().to_string();
        }
        if let Some(fs) = self.volume_of(disk, part).and_then(|v| v.fs.as_ref()) {
            return fs.name().to_string();
        }
        part.ptype.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parttype::{GPT_BASIC_DATA, GPT_EFI_SYSTEM, GPT_LINUX_FS};

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    #[test]
    fn unknown_layouts_never_advertise_unconfirmed_free_space() {
        let mut d = disk(vec![part(1, 10 * GIB, GIB, PartType::Gpt(GPT_BASIC_DATA))]);
        assert!(d.unallocated() > 0);
        d.style = PartitionStyle::Unknown;
        assert_eq!(d.segments(), [Segment::Partition(0)]);
        assert_eq!(d.unallocated(), 0);
        d.partitions.clear();
        assert!(d.segments().is_empty());
        let json = serde_json::to_string(&d.style).unwrap();
        assert_eq!(
            serde_json::from_str::<PartitionStyle>(&json).unwrap(),
            PartitionStyle::Unknown
        );
        assert_eq!(
            serde_json::from_str::<PartitionStyle>("\"Raw\"").unwrap(),
            PartitionStyle::Raw
        );
    }

    #[test]
    fn inventory_diagnostics_round_trip_without_changing_legacy_empty_snapshots() {
        let old = r#"{"disks":[],"volumes":[],"mappings":[]}"#;
        let mut snapshot: Snapshot = serde_json::from_str(old).unwrap();
        assert!(snapshot.diagnostics.is_empty() && !snapshot.volume_map_incomplete);
        assert_eq!(serde_json::to_string(&snapshot).unwrap(), old);
        snapshot.volume_map_incomplete = true;
        snapshot.diagnostics.push(crate::ReadIssue {
            source: "WMI disk inventory".into(),
            kind: crate::ReadIssueKind::Unavailable,
            detail: "injected read failure".into(),
        });
        let restored: Snapshot =
            serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        assert_eq!(snapshot, restored);
    }

    #[test]
    fn older_disk_snapshots_default_the_new_device_identity() {
        let mut value = serde_json::to_value(disk(Vec::new())).unwrap();
        value.as_object_mut().unwrap().remove("device_id").unwrap();
        let restored: Disk = serde_json::from_value(value).unwrap();
        assert!(restored.device_id.is_empty());
    }

    fn part(number: u32, offset: u64, length: u64, ptype: PartType) -> Partition {
        Partition {
            number,
            offset,
            length,
            ptype,
            name: String::new(),
            probed: None,
        }
    }

    fn disk(parts: Vec<Partition>) -> Disk {
        Disk {
            number: 1,
            device_id: String::new(),
            model: "Test SSD".into(),
            serial: String::new(),
            bus: BusKind::Nvme,
            media: MediaKind::Ssd,
            removable: false,
            size: 100 * GIB,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (17 * 1024, 100 * GIB - 17 * 1024),
            partitions: parts,
            health: Health::Healthy,
            image: None,
        }
    }

    #[test]
    fn segments_find_gaps() {
        let d = disk(vec![
            part(2, 101 * MIB, 40 * GIB, PartType::Gpt(GPT_BASIC_DATA)),
            part(1, MIB, 100 * MIB, PartType::Gpt(GPT_EFI_SYSTEM)),
            part(3, 50 * GIB, 10 * GIB, PartType::Gpt(GPT_LINUX_FS)),
        ]);
        let s = d.segments();
        // Leading 1 MiB alignment gap is under the threshold (1 MiB − 17 KiB).
        assert_eq!(s[0], Segment::Partition(1));
        assert_eq!(s[1], Segment::Partition(0));
        assert_eq!(
            s[2],
            Segment::Free {
                offset: 101 * MIB + 40 * GIB,
                length: 10 * GIB - 101 * MIB
            }
        );
        assert_eq!(s[3], Segment::Partition(2));
        assert!(matches!(s[4], Segment::Free { offset, .. } if offset == 60 * GIB));
        assert_eq!(s.len(), 5);
        assert_eq!(d.unallocated(), 10 * GIB - 101 * MIB + 40 * GIB - 17 * 1024);
    }

    #[test]
    fn extended_container_is_skipped() {
        let mut d = disk(vec![
            part(1, MIB, 10 * GIB, PartType::Mbr(0x07)),
            part(0, 10 * GIB + MIB, 20 * GIB, PartType::Mbr(0x0F)),
            part(5, 10 * GIB + 2 * MIB, 20 * GIB - MIB, PartType::Mbr(0x83)),
        ]);
        d.style = PartitionStyle::Mbr;
        d.usable = (512, 30 * GIB + MIB);
        let s = d.segments();
        assert_eq!(s, vec![Segment::Partition(0), Segment::Partition(2)]);
    }

    #[test]
    fn mapping_paths_keep_the_existing_json_shape() {
        let legacy = serde_json::json!({
            "letter": "Z",
            "target": r"\\owned\share",
            "kind": "Network"
        });
        let mapping: Mapping = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(mapping.target, PathBuf::from(r"\\owned\share"));
        assert_eq!(serde_json::to_value(mapping).unwrap(), legacy);
    }

    #[cfg(windows)]
    #[test]
    fn mapping_snapshots_round_trip_native_targets_without_display_aliases() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let units: Vec<_> = r"\\owned\".encode_utf16().chain([0xd800, 46, 32]).collect();
        let target = PathBuf::from(OsString::from_wide(&units));
        let alias = PathBuf::from(target.to_string_lossy().as_ref());
        for kind in [MappingKind::Network, MappingKind::Subst] {
            let snapshot = Snapshot {
                mappings: vec![Mapping {
                    letter: 'Z',
                    target: target.clone(),
                    kind,
                }],
                ..Default::default()
            };
            let bytes = serde_json::to_vec(&snapshot).unwrap();
            let restored: Snapshot = serde_json::from_slice(&bytes).unwrap();
            let restored = &restored.mapping('Z').unwrap().target;
            assert_eq!(restored, &target);
            assert_ne!(restored, &alias);
        }
    }

    #[test]
    fn locate_by_letter() {
        let d = disk(vec![part(2, MIB, 40 * GIB, PartType::Gpt(GPT_BASIC_DATA))]);
        let v = Volume {
            path: r"\\?\Volume{x}\".into(),
            mount_points: vec![r"C:\mnt\d\".into(), r"D:\".into()],
            label: "Data".into(),
            fs: Some(FsKind::Ntfs),
            space: None,
            extents: vec![Extent {
                disk: 1,
                offset: MIB,
                length: 40 * GIB,
            }],
            drive_type: DriveType::Fixed,
        };
        assert_eq!(v.letter(), Some('D'));
        assert_eq!(v.folder_mounts().collect::<Vec<_>>(), vec![r"C:\mnt\d\"]);
        let snap = Snapshot {
            disks: vec![d],
            volumes: vec![v],
            mappings: vec![],
            diagnostics: Vec::new(),
            volume_map_incomplete: false,
        };
        let (d, p, _) = snap.locate('D').unwrap();
        assert_eq!(p.unwrap().number, 2);
        assert_eq!(snap.describe(d, p.unwrap()), "NTFS");
        assert!(snap.locate('E').is_none());
    }
}
