use serde::{Deserialize, Serialize};
use std::{fs::File, fs::Metadata, io};

mod access;
pub use access::{open_for_update, open_snapshot};
pub use lucis_rover_core::path::os_path;

#[cfg(windows)]
mod config;
#[cfg(windows)]
pub use config::long_paths_enabled;
#[cfg(windows)]
mod version;
#[cfg(windows)]
pub use version::file_version;

pub mod copy;
#[cfg(windows)]
mod copy_windows;
#[cfg(windows)]
mod creation_windows;
pub mod links;
#[cfg(windows)]
mod links_windows;
#[cfg(windows)]
pub mod locks;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub volume: u64,
    pub file: [u8; 16],
}

#[derive(Debug)]
pub struct CreationError {
    pub error: io::Error,
    /// Creation may have succeeded without a confirmed identity or successful exact cleanup.
    pub uncertain: bool,
}

impl std::fmt::Display for CreationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for CreationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Keeps a particular file object alive without trusting its current pathname.
#[derive(Debug)]
pub struct FileReference {
    file: File,
    identity: FileIdentity,
}

impl FileReference {
    pub fn identity(&self) -> FileIdentity {
        self.identity
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }
}

#[cfg(windows)]
pub use copy_windows::copy_file;
#[cfg(windows)]
pub use creation_windows::CreatedEntry;
#[cfg(windows)]
pub use windows::move_no_replace;
