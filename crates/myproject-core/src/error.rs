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
    PathTooLong,
    InvalidName,
    UnsupportedFilesystem,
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
            FsErrorKind::PathTooLong => {
                "The path is too long for the target filesystem or application."
            }
            FsErrorKind::InvalidName => {
                "The path contains characters or names that aren't valid here."
            }
            FsErrorKind::UnsupportedFilesystem => {
                "Windows doesn't recognize this volume's filesystem (it may be a Linux or unformatted partition)."
            }
            FsErrorKind::Other => "The location couldn't be opened.",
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
            206 => return FsErrorKind::PathTooLong,
            123 | 161 => return FsErrorKind::InvalidName,
            1005 => return FsErrorKind::UnsupportedFilesystem,
            _ => {}
        }
    }
    match err.kind() {
        io::ErrorKind::NotFound => FsErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => FsErrorKind::PermissionDenied,
        io::ErrorKind::NotADirectory => FsErrorKind::NotADirectory,
        io::ErrorKind::InvalidFilename => FsErrorKind::InvalidName,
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
    }
}
