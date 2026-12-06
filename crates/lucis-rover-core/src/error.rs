use std::{
    fmt, io,
    path::{Path, PathBuf},
};

/// Why a filesystem request failed, in terms a user can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsErrorKind {
    NotFound,
    PermissionDenied,
    NotADirectory,
    DeviceNotReady,
    NetworkUnavailable,
    /// The network location wants a user name and password.
    SignInRequired,
    PathTooLong,
    InvalidName,
    UnsupportedFilesystem,
    InUse,
    DiskFull,
    AlreadyExists,
    Cancelled,
    Other,
}

#[derive(Debug, Clone)]
pub struct FsError {
    pub kind: FsErrorKind,
    pub path: PathBuf,
    pub detail: String,
}

impl FsError {
    pub fn from_io(path: &Path, err: &io::Error) -> Self {
        Self {
            kind: classify(err),
            path: path.to_path_buf(),
            detail: err.to_string(),
        }
    }

    /// One-line explanation shown to the user.
    pub fn summary(&self) -> &'static str {
        match self.kind {
            FsErrorKind::NotFound => {
                "This location doesn't exist (it may have been moved, renamed or deleted)."
            }
            FsErrorKind::PermissionDenied => {
                "Access denied. Your account doesn't have permission to open this location."
            }
            FsErrorKind::NotADirectory => "This is a file, not a folder.",
            FsErrorKind::DeviceNotReady => {
                "The drive isn't ready. Insert media or reconnect the device."
            }
            FsErrorKind::NetworkUnavailable => {
                "The network location can't be reached. Check the connection or share name."
            }
            FsErrorKind::SignInRequired => "This network location needs a user name and password.",
            FsErrorKind::PathTooLong => {
                "The path is too long for the target filesystem or application."
            }
            FsErrorKind::InvalidName => {
                "The path contains characters or names that aren't valid here."
            }
            FsErrorKind::UnsupportedFilesystem => {
                "Windows doesn't recognize this volume's filesystem (it may be a Linux or unformatted partition)."
            }
            FsErrorKind::InUse => "The item is open in another program.",
            FsErrorKind::DiskFull => "There isn't enough free space on the drive.",
            FsErrorKind::AlreadyExists => "An item with this name already exists.",
            FsErrorKind::Cancelled => "The operation was cancelled.",
            FsErrorKind::Other => "The location couldn't be opened.",
        }
    }

    /// Short reason for a failed file operation, e.g. "it's open in another program".
    pub fn reason(&self) -> &'static str {
        match self.kind {
            FsErrorKind::NotFound => "it no longer exists",
            FsErrorKind::PermissionDenied => {
                "access is denied (it may be read-only, protected or in use)"
            }
            FsErrorKind::NotADirectory => "a file is in the way where a folder is needed",
            FsErrorKind::DeviceNotReady => "the drive isn't ready",
            FsErrorKind::NetworkUnavailable => "the network location can't be reached",
            FsErrorKind::SignInRequired => "the network location needs you to sign in",
            FsErrorKind::PathTooLong => "the path is too long for the target",
            FsErrorKind::InvalidName => "the name isn't valid on the target drive",
            FsErrorKind::UnsupportedFilesystem => "Windows can't write to this filesystem",
            FsErrorKind::InUse => "it's open in another program",
            FsErrorKind::DiskFull => "the target drive is full",
            FsErrorKind::AlreadyExists => "an item with that name already exists",
            FsErrorKind::Cancelled => "it was cancelled",
            FsErrorKind::Other => "of an unexpected error",
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.summary(), self.detail)
    }
}

fn classify(err: &io::Error) -> FsErrorKind {
    if let Some(code) = err.raw_os_error() {
        // Win32 error codes.
        match code {
            2 | 3 | 15 => return FsErrorKind::NotFound,
            5 | 1920 => return FsErrorKind::PermissionDenied,
            267 => return FsErrorKind::NotADirectory,
            21 => return FsErrorKind::DeviceNotReady,
            51 | 53 | 64 | 67 | 1222 | 1231 => return FsErrorKind::NetworkUnavailable,
            86 | 1244 | 1326 | 1327 | 1330 | 1907 => return FsErrorKind::SignInRequired,
            206 => return FsErrorKind::PathTooLong,
            123 | 161 => return FsErrorKind::InvalidName,
            1005 => return FsErrorKind::UnsupportedFilesystem,
            32 | 33 => return FsErrorKind::InUse,
            39 | 112 => return FsErrorKind::DiskFull,
            80 | 183 => return FsErrorKind::AlreadyExists,
            1223 | 1235 => return FsErrorKind::Cancelled,
            _ => {}
        }
    }
    match err.kind() {
        io::ErrorKind::NotFound => FsErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => FsErrorKind::PermissionDenied,
        io::ErrorKind::NotADirectory => FsErrorKind::NotADirectory,
        io::ErrorKind::InvalidFilename => FsErrorKind::InvalidName,
        io::ErrorKind::AlreadyExists => FsErrorKind::AlreadyExists,
        io::ErrorKind::StorageFull => FsErrorKind::DiskFull,
        io::ErrorKind::Interrupted => FsErrorKind::Cancelled,
        _ => FsErrorKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_windows_codes() {
        let k = |c| FsError::from_io(Path::new("x"), &io::Error::from_raw_os_error(c)).kind;
        assert_eq!(k(5), FsErrorKind::PermissionDenied);
        assert_eq!(k(21), FsErrorKind::DeviceNotReady);
        assert_eq!(k(267), FsErrorKind::NotADirectory);
        assert_eq!(k(1005), FsErrorKind::UnsupportedFilesystem);
        assert_eq!(k(53), FsErrorKind::NetworkUnavailable);
        assert_eq!(k(1326), FsErrorKind::SignInRequired);
        assert_eq!(k(32), FsErrorKind::InUse);
        assert_eq!(k(112), FsErrorKind::DiskFull);
        assert_eq!(k(183), FsErrorKind::AlreadyExists);
    }
}
