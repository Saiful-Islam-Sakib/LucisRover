#![forbid(unsafe_code)]

pub mod capabilities;
pub mod foldersize;
#[cfg(windows)]
pub mod git;
pub mod listing_changes;
#[cfg(windows)]
pub mod logging;
pub mod operation_changes;
#[cfg(windows)]
pub mod persistence;
pub mod tags;
pub mod updates;
pub mod watch;
