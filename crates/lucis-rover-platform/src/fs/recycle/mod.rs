//! Portable recycle receipts shared by native adapters and operation orchestration.

use lucis_rover_core::path_serde;
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[cfg(windows)]
pub mod list;
#[cfg(windows)]
pub mod record;
#[cfg(windows)]
pub mod shell;

/// Identifies one item in the Recycle Bin so exactly that item can be restored later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// Where the item lived before it was recycled.
    #[serde(with = "path_serde")]
    pub original: PathBuf,
    /// Platform handle for the recycled item (on Windows, its `$I…` info file).
    #[serde(with = "path_serde")]
    pub handle: PathBuf,
}

#[derive(Debug)]
pub struct TrashReceipt {
    /// The caller's path, retained even when the native operation expands an alias.
    pub requested: PathBuf,
    pub ticket: Ticket,
    /// False for a recycled descendant or an incompletely recycled requested item.
    pub complete: bool,
}

#[derive(Debug)]
pub struct TrashError {
    pub receipts: Vec<TrashReceipt>,
    /// Requested/native aliases whose changes cannot safely be retried or projected as full deletion.
    pub uncertain: Vec<PathBuf>,
    pub path: PathBuf,
    pub error: io::Error,
}

impl TrashError {
    pub fn new(path: PathBuf, error: io::Error) -> Self {
        Self {
            receipts: Vec::new(),
            uncertain: Vec::new(),
            path,
            error,
        }
    }
}

impl std::fmt::Display for TrashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for TrashError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

pub type TrashResult = Result<Vec<TrashReceipt>, TrashError>;
