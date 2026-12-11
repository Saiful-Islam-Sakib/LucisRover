use serde::{Deserialize, Serialize};
use std::{fs::File, fs::Metadata, io, io::Read};

mod access;
pub use access::{open_for_update, open_snapshot};
pub use lucis_rover_core::path::os_path;

/// Reads at most `limit` bytes plus one probe byte, even when earlier metadata is stale.
pub fn read_bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let probe_limit = limit
        .checked_add(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Read limit is too large"))?;
    let mut bytes = Vec::new();
    reader.take(probe_limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(windows)]
mod config;
#[cfg(windows)]
pub use config::long_paths_enabled;
#[cfg(windows)]
mod version;
#[cfg(windows)]
pub use version::file_version;
#[cfg(windows)]
pub mod volume;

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
#[cfg(windows)]
pub mod ntfs;
pub mod osfs;
#[cfg(windows)]
pub mod properties;
pub mod recycle;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::link_count;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::link_count;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub volume: u64,
    pub file: [u8; 16],
}

/// Identity of the directory entry itself, without following a final link or junction.
#[cfg(windows)]
pub fn entry_identity(path: &std::path::Path) -> io::Result<FileIdentity> {
    Ok(FileReference::open(path)?.identity())
}

/// Identity of the directory entry itself, without following a final symbolic link.
#[cfg(unix)]
pub fn entry_identity(path: &std::path::Path) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path)?;
    let mut file = [0; 16];
    file[..8].copy_from_slice(&metadata.ino().to_le_bytes());
    Ok(FileIdentity {
        volume: metadata.dev(),
        file,
    })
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

    pub fn link_count(&self) -> io::Result<u64> {
        link_count(&self.file)
    }
}

#[cfg(windows)]
pub use copy_windows::copy_file;
#[cfg(windows)]
pub use creation_windows::CreatedEntry;
#[cfg(windows)]
pub use windows::move_no_replace;
