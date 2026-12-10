//! Platform-neutral storage model: disks, partitions, volumes, filesystem detection from
//! raw superblocks, and partition-type names. Windows enumeration lives in platform.

#![forbid(unsafe_code)]

pub mod detect;
pub mod helper;
pub mod model;
pub mod parttype;
pub mod read;
pub mod smart;

pub use detect::{FsInfo, FsKind, PROBE_LEN, detect_fs};
pub use model::*;
pub use read::{ReadIssue, ReadIssueKind, ReadReport};
