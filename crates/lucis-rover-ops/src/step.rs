pub use lucis_rover_core::links::LinkKind;
use lucis_rover_core::path_serde;
use lucis_rover_platform::fs::FileIdentity;
use lucis_rover_platform::fs::links::LinkSnapshot;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A persisted guard for a confirmed filesystem entry, not an open filesystem lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedFile {
    #[serde(with = "path_serde")]
    pub path: PathBuf,
    pub identity: FileIdentity,
}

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

/// One primitive filesystem action. Plans and undo records are lists of steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Create a folder (merging silently when it already exists).
    MkDir(#[serde(with = "path_serde")] PathBuf),
    /// Copy one file.
    Copy {
        #[serde(with = "path_serde")]
        src: PathBuf,
        #[serde(with = "path_serde")]
        dst: PathBuf,
        size: u64,
    },
    /// Move or rename a file or folder: a rename on the same volume, copy + delete across volumes.
    Move {
        #[serde(with = "path_serde")]
        src: PathBuf,
        #[serde(with = "path_serde")]
        dst: PathBuf,
        size: u64,
    },
    /// Move a previously confirmed file only while its source identity still matches.
    MoveOwned {
        src: OwnedFile,
        #[serde(with = "path_serde")]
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
    Link {
        #[serde(with = "path_serde")]
        src: PathBuf,
        #[serde(with = "path_serde")]
        dst: PathBuf,
    },
    /// Remove a folder left empty after its contents were moved; non-empty folders stay.
    RemoveDirIfEmpty(#[serde(with = "path_serde")] PathBuf),
    /// Remove only the confirmed created directory, and only while it is still empty.
    RemoveDirOwnedIfEmpty(OwnedFile),
    /// Send items to the Recycle Bin.
    Trash(#[serde(with = "path_serde::vec")] Vec<PathBuf>),
    /// Recycle only the confirmed file objects, never later occupants of their pathnames.
    TrashOwned(Vec<OwnedFile>),
    /// Put recycled items back where they came from.
    Restore(Vec<Ticket>),
    /// Delete permanently. Can't be undone.
    Delete(#[serde(with = "path_serde")] PathBuf),
    /// Create a new symbolic link, hard link or junction at `link` pointing to `target`.
    MakeLink {
        #[serde(with = "path_serde")]
        target: PathBuf,
        #[serde(with = "path_serde")]
        link: PathBuf,
        kind: LinkKind,
    },
    /// Remove a symbolic link or junction (never its target). Refuses anything else.
    Unlink(#[serde(with = "path_serde")] PathBuf),
    /// Remove only the confirmed symbolic link or junction, never a later occupant.
    UnlinkOwned(OwnedFile),
    /// Recreate the captured link, including a dangling target and native/relative reparse data.
    RestoreLink {
        #[serde(with = "path_serde")]
        link: PathBuf,
        snapshot: LinkSnapshot,
    },
}

impl Step {
    /// Filesystem locations associated with the action, for invalidation and failure reporting.
    pub fn visit_paths(&self, mut visit: impl FnMut(&Path)) {
        match self {
            Self::MkDir(p) | Self::RemoveDirIfEmpty(p) | Self::Delete(p) | Self::Unlink(p) => {
                visit(p);
            }
            Self::MakeLink { link, .. } | Self::RestoreLink { link, .. } => visit(link),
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
            Self::RemoveDirOwnedIfEmpty(dir) | Self::UnlinkOwned(dir) => visit(&dir.path),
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
            Step::MakeLink { link, .. } | Step::RestoreLink { link, .. } => Some(link),
            Step::Copy { src, .. } | Step::Move { src, .. } | Step::Link { src, .. } => Some(src),
            Step::MoveOwned { src, .. } | Step::FinishMove { src, .. } => Some(&src.path),
            Step::RemoveDirOwnedIfEmpty(dir) | Step::UnlinkOwned(dir) => Some(&dir.path),
            Step::Trash(paths) => paths.first().map(|p| p.as_path()),
            Step::TrashOwned(files) => files.first().map(|f| f.path.as_path()),
            Step::Restore(tickets) => tickets.first().map(|t| t.original.as_path()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn native_json_preserves_operation_paths_tickets_and_guards() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let native = PathBuf::from(r"\\?\C:\native").join(OsString::from_wide(&[
            0xd800,
            b'.'.into(),
            b' '.into(),
        ]));
        let other = native.join(OsString::from_wide(&[0xdc00]));
        let owned = OwnedFile {
            path: native.clone(),
            identity: FileIdentity {
                volume: 7,
                file: [3; 16],
            },
        };
        let steps = vec![
            Step::MkDir(native.clone()),
            Step::Copy {
                src: native.clone(),
                dst: other.clone(),
                size: 3,
            },
            Step::Move {
                src: native.clone(),
                dst: other.clone(),
                size: 3,
            },
            Step::MoveOwned {
                src: owned.clone(),
                dst: other.clone(),
                size: 3,
            },
            Step::FinishMove {
                src: owned.clone(),
                dst: OwnedFile {
                    path: other.clone(),
                    ..owned.clone()
                },
                size: 3,
            },
            Step::Link {
                src: native.clone(),
                dst: other.clone(),
            },
            Step::RemoveDirIfEmpty(native.clone()),
            Step::RemoveDirOwnedIfEmpty(owned.clone()),
            Step::Trash(vec![native.clone(), "ordinary".into()]),
            Step::TrashOwned(vec![owned]),
            Step::Restore(vec![Ticket {
                original: native.clone(),
                handle: other.clone(),
            }]),
            Step::Delete(native.clone()),
            Step::MakeLink {
                target: native.clone(),
                link: other,
                kind: LinkKind::Hard,
            },
            Step::Unlink(native),
        ];
        let json = serde_json::to_string(&steps).expect("native history must serialize");
        let restored: Vec<Step> =
            serde_json::from_str(&json).expect("native history must deserialize");
        assert_eq!(restored, steps);

        let legacy = r#"[{"Copy":{"src":"C:\\old","dst":"D:\\new","size":8}}]"#;
        let restored: Vec<Step> = serde_json::from_str(legacy).unwrap();
        assert_eq!(serde_json::to_string(&restored).unwrap(), legacy);
    }

    #[test]
    #[cfg(windows)]
    fn link_snapshot_json_rejects_oversized_and_malformed_native_data() {
        let temp = crate::testutil::TempDir::new("step-link-snapshot");
        let link = temp.path().join("link");
        let identity =
            lucis_rover_platform::fs::links::create_junction(temp.path(), &link).unwrap();
        let snapshot = lucis_rover_platform::fs::links::remove_link(&link, identity).unwrap();
        let step = Step::RestoreLink { link, snapshot };
        let valid = serde_json::to_value(&step).unwrap();
        assert_eq!(serde_json::from_value::<Step>(valid.clone()).unwrap(), step);

        let mut oversized = valid.clone();
        oversized["RestoreLink"]["snapshot"]["data"] = serde_json::json!(vec![0u8; 16 * 1024 + 1]);
        let error = serde_json::from_value::<Step>(oversized).unwrap_err();
        assert!(error.to_string().contains("exceeds 16 KiB"));

        let mut malformed = valid.clone();
        malformed["RestoreLink"]["snapshot"]["data"][8] = serde_json::json!(1);
        assert!(serde_json::from_value::<Step>(malformed).is_err());
        let mut wrong_type = valid;
        wrong_type["RestoreLink"]["snapshot"]["directory"] = serde_json::json!(false);
        assert!(serde_json::from_value::<Step>(wrong_type).is_err());
    }

    #[test]
    fn native_json_rejects_invalid_paths_without_retargeting_them() {
        let foreign = if cfg!(windows) {
            r#"{"MkDir":{"unix_bytes":[255]}}"#
        } else {
            r#"{"MkDir":{"windows_utf16":[55296]}}"#
        };
        for json in [
            foreign,
            r#"{"MkDir":{"windows_utf16":[55296,0]}}"#,
            r#"{"MkDir":{"windows_utf16":[65536]}}"#,
            r#"{"MkDir":{"windows_utf16":[55296],"extra":[]}}"#,
            r#"{"Trash":["okay",{"unix_bytes":[0]}]}"#,
            r#"{"MkDir":"before\u0000after"}"#,
        ] {
            assert!(serde_json::from_str::<Step>(json).is_err(), "{json}");
        }
        assert!(serde_json::to_string(&Step::MkDir("before\0after".into())).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn native_json_preserves_unix_path_bytes_in_mixed_lists() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};

        let native = PathBuf::from(OsString::from_vec(vec![b'/', 0xff, b'.', b' ']));
        let step = Step::Trash(vec!["ordinary".into(), native]);
        let json = serde_json::to_string(&step).unwrap();
        assert_eq!(serde_json::from_str::<Step>(&json).unwrap(), step);
    }
}
