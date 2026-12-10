//! Versioned, narrowly scoped protocol for the optional elevated storage helper.

use serde::{Deserialize, Serialize};

pub const HELPER_PROTOCOL_VERSION: u32 = 5;
pub const MAX_REQUEST_BYTES: usize = 8192;
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperRequest {
    pub version: u32,
    pub action: HelperAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum HelperAction {
    SetMountPoint {
        volume_path: String,
        mount_point: String,
    },
    RemoveMountPoint {
        volume_path: String,
        mount_point: String,
    },
    AttachLinuxDisk {
        disk: DiskRef,
    },
    DetachLinuxDisk {
        disk: DiskRef,
    },
    /// Read-only: Windows' storage reliability counters for one disk. The response message is a
    /// JSON [crate::smart::SmartReport].
    ReadDriveHealth {
        disk: DiskRef,
    },
    /// Disk management (off unless the user enables it). The helper re-checks every reference
    /// against the live disk and refuses the disk Windows runs from.
    FormatPartition {
        part: PartRef,
        fs: FsChoice,
        label: String,
        quick: bool,
    },
    CreatePartition {
        disk: DiskRef,
        offset: u64,
        size: u64,
        fs: FsChoice,
        label: String,
    },
    DeletePartition {
        part: PartRef,
    },
    ResizePartition {
        part: PartRef,
        new_length: u64,
    },
    /// Sets up a blank (raw) disk with a GPT partition table.
    InitializeDisk {
        disk: DiskRef,
    },
}

/// A disk as the app saw it. The PnP identity and size guard against disk-number reuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskRef {
    pub number: u32,
    pub size: u64,
    pub device_id: String,
}

/// A partition as the app saw it; number, offset and length must still match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRef {
    pub disk: DiskRef,
    pub number: u32,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsChoice {
    Ntfs,
    ExFat,
    Fat32,
    ReFs,
}

impl FsChoice {
    pub const ALL: [Self; 4] = [Self::Ntfs, Self::ExFat, Self::Fat32, Self::ReFs];

    /// The name `Format-Volume -FileSystem` takes, also shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ntfs => "NTFS",
            Self::ExFat => "exFAT",
            Self::Fat32 => "FAT32",
            Self::ReFs => "ReFS",
        }
    }

    fn max_label(self) -> usize {
        match self {
            Self::Fat32 => 11,
            Self::ExFat => 15,
            Self::Ntfs | Self::ReFs => 32,
        }
    }

    /// Windows formats FAT32 only up to 32 GB.
    pub fn max_size(self) -> Option<u64> {
        (self == Self::Fat32).then_some(32 << 30)
    }
}

/// Why label can't be used for s, if it can't.
pub fn label_problem(fs: FsChoice, label: &str) -> Option<String> {
    if label.chars().count() > fs.max_label() {
        return Some(format!(
            "{} labels can be at most {} characters.",
            fs.name(),
            fs.max_label()
        ));
    }
    let bad = |c: char| c.is_control() || "*?/\\|.,;:+=[]<>\"".contains(c);
    label
        .chars()
        .any(bad)
        .then(|| "Labels can't contain * ? / \\ | . , ; : + = [ ] < > \" .".to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperResponse {
    pub ok: bool,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_each_file_systems_rules() {
        assert!(label_problem(FsChoice::Ntfs, "My Backup 2024").is_none());
        assert!(label_problem(FsChoice::Fat32, "TWELVE CHARS").is_some());
        assert!(label_problem(FsChoice::ExFat, "a/b").is_some());
        assert!(label_problem(FsChoice::Ntfs, "").is_none());
    }

    #[test]
    fn helper_request_round_trips_and_rejects_unknown_operations() {
        let request = HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action: HelperAction::SetMountPoint {
                volume_path: r"\\?\Volume{00000000-0000-0000-0000-000000000001}\".into(),
                mount_point: r"R:\".into(),
            },
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<HelperRequest>(&json).unwrap(),
            request
        );
        assert!(
            serde_json::from_str::<HelperRequest>(
                r#"{"version":1,"action":{"operation":"format"}}"#
            )
            .is_err()
        );
        for action in [
            HelperAction::AttachLinuxDisk {
                disk: DiskRef {
                    number: 4,
                    size: 1 << 40,
                    device_id: "SCSI\\DISK&VEN_TEST".into(),
                },
            },
            HelperAction::DetachLinuxDisk {
                disk: DiskRef {
                    number: 4,
                    size: 1 << 40,
                    device_id: "SCSI\\DISK&VEN_TEST".into(),
                },
            },
            HelperAction::ReadDriveHealth {
                disk: DiskRef {
                    number: 1,
                    size: 1 << 40,
                    device_id: "SCSI\\DISK&VEN_TEST".into(),
                },
            },
            HelperAction::FormatPartition {
                part: PartRef {
                    disk: DiskRef {
                        number: 2,
                        size: 1 << 40,
                        device_id: "SCSI\\DISK&VEN_TEST".into(),
                    },
                    number: 1,
                    offset: 1 << 20,
                    length: 1 << 30,
                },
                fs: FsChoice::ExFat,
                label: "Backup".into(),
                quick: true,
            },
            HelperAction::InitializeDisk {
                disk: DiskRef {
                    number: 3,
                    size: 1 << 34,
                    device_id: "SCSI\\DISK&VEN_TEST".into(),
                },
            },
        ] {
            let request = HelperRequest {
                version: HELPER_PROTOCOL_VERSION,
                action,
            };
            let json = serde_json::to_string(&request).unwrap();
            assert_eq!(
                serde_json::from_str::<HelperRequest>(&json).unwrap(),
                request
            );
        }
    }
}
