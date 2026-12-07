use serde::{Deserialize, Serialize};
use std::{fs::File, fs::Metadata, io};

pub mod copy;
#[cfg(windows)]
mod copy_windows;
#[cfg(windows)]
mod creation_windows;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub volume: u64,
    pub file: [u8; 16],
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
