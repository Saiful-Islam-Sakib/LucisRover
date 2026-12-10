//! Safe application facade for native storage inventory, health and eject.

#![forbid(unsafe_code)]

pub use lucis_rover_platform::storage::{drive_health, eject, snapshot, snapshot_until};
