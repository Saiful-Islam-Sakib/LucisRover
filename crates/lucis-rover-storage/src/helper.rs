//! Versioned, narrowly scoped protocol for the optional elevated storage helper.

use serde::{Deserialize, Serialize};

pub const HELPER_PROTOCOL_VERSION: u32 = 3;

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
        mount_point: String,
    },
    AttachLinuxDisk {
        disk_number: u32,
    },
    DetachLinuxDisk {
        disk_number: u32,
    },
    /// Read-only: Windows' storage reliability counters for one disk. The response message is a
    /// JSON [crate::smart::SmartReport].
    ReadDriveHealth {
        disk_number: u32,
    },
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
            HelperAction::AttachLinuxDisk { disk_number: 4 },
            HelperAction::DetachLinuxDisk { disk_number: 4 },
            HelperAction::ReadDriveHealth { disk_number: 1 },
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
