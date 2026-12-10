//! Safe application facade for native storage inventory, health and eject.

#![forbid(unsafe_code)]

pub use lucis_rover_platform::storage::admin::{validate_disk_identity, validate_linux_disk};
pub use lucis_rover_platform::storage::{
    EjectTarget, drive_health, eject, eject_target, snapshot, snapshot_until,
};
