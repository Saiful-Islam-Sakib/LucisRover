use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Identifies one item in the Recycle Bin so exactly that item can be restored later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// Where the item lived before it was recycled.
    pub original: PathBuf,
    /// Platform handle for the recycled item (on Windows, its `$I…` info file).
    pub handle: PathBuf,
}

/// One primitive filesystem action. Plans and undo records are lists of steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Create a folder (merging silently when it already exists).
    MkDir(PathBuf),
    /// Copy one file.
    Copy {
        src: PathBuf,
        dst: PathBuf,
        size: u64,
    },
    /// Move or rename a file or folder: a rename on the same volume, copy + delete across volumes.
    Move {
        src: PathBuf,
        dst: PathBuf,
        size: u64,
    },
    /// Copy a symbolic link or junction itself rather than its target.
    Link { src: PathBuf, dst: PathBuf },
    /// Remove a folder left empty after its contents were moved; non-empty folders stay.
    RemoveDirIfEmpty(PathBuf),
    /// Send items to the Recycle Bin.
    Trash(Vec<PathBuf>),
    /// Put recycled items back where they came from.
    Restore(Vec<Ticket>),
    /// Delete permanently. Can't be undone.
    Delete(PathBuf),
}

impl Step {
    /// Bytes this step copies (used for progress and free-space checks).
    pub fn bytes(&self) -> u64 {
        match self {
            Step::Copy { size, .. } | Step::Move { size, .. } => *size,
            _ => 0,
        }
    }

    /// The path the user would recognize this step by.
    pub fn subject(&self) -> Option<&std::path::Path> {
        match self {
            Step::MkDir(p) | Step::RemoveDirIfEmpty(p) | Step::Delete(p) => Some(p),
            Step::Copy { src, .. } | Step::Move { src, .. } | Step::Link { src, .. } => Some(src),
            Step::Trash(paths) => paths.first().map(|p| p.as_path()),
            Step::Restore(tickets) => tickets.first().map(|t| t.original.as_path()),
        }
    }
}
