use lucis_rover_platform::fs::FileIdentity;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A persisted guard for a confirmed filesystem entry, not an open filesystem lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedFile {
    pub path: PathBuf,
    pub identity: FileIdentity,
}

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
    /// Move a previously confirmed file only while its source identity still matches.
    MoveOwned {
        src: OwnedFile,
        dst: PathBuf,
        size: u64,
    },
    /// A cross-volume copy already exists; verify both files and remove only the matching source.
    FinishMove {
        src: OwnedFile,
        dst: OwnedFile,
        size: u64,
    },
    /// Copy a symbolic link or junction itself rather than its target.
    Link { src: PathBuf, dst: PathBuf },
    /// Remove a folder left empty after its contents were moved; non-empty folders stay.
    RemoveDirIfEmpty(PathBuf),
    /// Remove only the confirmed created directory, and only while it is still empty.
    RemoveDirOwnedIfEmpty(OwnedFile),
    /// Send items to the Recycle Bin.
    Trash(Vec<PathBuf>),
    /// Recycle only the confirmed file objects, never later occupants of their pathnames.
    TrashOwned(Vec<OwnedFile>),
    /// Put recycled items back where they came from.
    Restore(Vec<Ticket>),
    /// Delete permanently. Can't be undone.
    Delete(PathBuf),
    /// Create a new symbolic link, hard link or junction at `link` pointing to `target`.
    MakeLink {
        target: PathBuf,
        link: PathBuf,
        kind: LinkKind,
    },
    /// Remove a symbolic link or junction (never its target). Refuses anything else.
    Unlink(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkKind {
    /// Points to a path; works for files and folders, anywhere (needs Developer Mode or
    /// administrator rights on Windows).
    Symbolic,
    /// A second name for the same file on the same drive.
    Hard,
    /// A folder that points to another folder on a local drive (Windows only).
    Junction,
}

impl LinkKind {
    pub fn noun(self) -> &'static str {
        match self {
            LinkKind::Symbolic => "symbolic link",
            LinkKind::Hard => "hard link",
            LinkKind::Junction => "junction",
        }
    }
}

impl Step {
    /// Filesystem locations associated with the action, for invalidation and failure reporting.
    pub fn visit_paths(&self, mut visit: impl FnMut(&Path)) {
        match self {
            Self::MkDir(p) | Self::RemoveDirIfEmpty(p) | Self::Delete(p) | Self::Unlink(p) => {
                visit(p);
            }
            Self::MakeLink { link, .. } => visit(link),
            Self::Copy { src, dst, .. } | Self::Move { src, dst, .. } | Self::Link { src, dst } => {
                visit(src);
                visit(dst);
            }
            Self::MoveOwned { src, dst, .. } => {
                visit(&src.path);
                visit(dst);
            }
            Self::FinishMove { src, dst, .. } => {
                visit(&src.path);
                visit(&dst.path);
            }
            Self::Trash(paths) => paths.iter().for_each(|p| visit(p)),
            Self::RemoveDirOwnedIfEmpty(dir) => visit(&dir.path),
            Self::TrashOwned(files) => files.iter().for_each(|f| visit(&f.path)),
            Self::Restore(tickets) => tickets.iter().for_each(|t| visit(&t.original)),
        }
    }

    /// Bytes this step copies (used for progress and free-space checks).
    pub fn bytes(&self) -> u64 {
        match self {
            Step::Copy { size, .. } | Step::Move { size, .. } | Step::MoveOwned { size, .. } => {
                *size
            }
            _ => 0,
        }
    }

    /// The path the user would recognize this step by.
    pub fn subject(&self) -> Option<&std::path::Path> {
        match self {
            Step::MkDir(p) | Step::RemoveDirIfEmpty(p) | Step::Delete(p) | Step::Unlink(p) => {
                Some(p)
            }
            Step::MakeLink { link, .. } => Some(link),
            Step::Copy { src, .. } | Step::Move { src, .. } | Step::Link { src, .. } => Some(src),
            Step::MoveOwned { src, .. } | Step::FinishMove { src, .. } => Some(&src.path),
            Step::RemoveDirOwnedIfEmpty(dir) => Some(&dir.path),
            Step::Trash(paths) => paths.first().map(|p| p.as_path()),
            Step::TrashOwned(files) => files.first().map(|f| f.path.as_path()),
            Step::Restore(tickets) => tickets.first().map(|t| t.original.as_path()),
        }
    }
}
