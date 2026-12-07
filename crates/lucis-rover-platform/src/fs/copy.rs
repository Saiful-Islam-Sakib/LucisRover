use super::FileReference;
use std::{fmt, io};

#[derive(Debug)]
pub struct CopyReceipt {
    pub bytes: u64,
    pub source: FileReference,
    pub destination: FileReference,
}

#[derive(Debug)]
pub struct CopyError {
    pub error: io::Error,
    pub destination: Option<FileReference>,
    /// Native mutation may have occurred without an identified destination object.
    pub uncertain: bool,
}

impl CopyError {
    pub fn before_copy(error: io::Error) -> Self {
        Self {
            error,
            destination: None,
            uncertain: false,
        }
    }

    pub fn into_io(self) -> io::Error {
        if let Some(destination) = self.destination
            && let Err(cleanup) = destination.discard()
        {
            return io::Error::new(
                self.error.kind(),
                format!(
                    "{}; owned partial-copy cleanup failed: {cleanup}; inspect the destination",
                    self.error
                ),
            );
        }
        if self.uncertain {
            io::Error::new(
                self.error.kind(),
                format!(
                    "{}; copy effects weren't confirmed; inspect the destination before retrying",
                    self.error
                ),
            )
        } else {
            self.error
        }
    }
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for CopyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

pub type CopyResult = Result<CopyReceipt, CopyError>;

pub fn copied_bytes(result: CopyResult) -> io::Result<u64> {
    result
        .map(|receipt| receipt.bytes)
        .map_err(CopyError::into_io)
}
