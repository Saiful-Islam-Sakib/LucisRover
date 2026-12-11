use std::{fs, io};

use crate::{entry::Entry, tasks::CancelToken};

use super::{Location, classify};

pub struct VirtualEntry {
    pub location: Location,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

pub enum ProviderEntry {
    Filesystem(Entry),
    Virtual(VirtualEntry),
}

#[derive(Default)]
pub struct ListSummary {
    pub skipped: usize,
    pub truncated: bool,
}

/// Streaming directory enumeration. The caller owns batching, backpressure and task lifetime.
/// A stopped receiver must return an error; providers must not continue emitting after it.
pub trait LocationProvider: Send + Sync {
    fn list(
        &self,
        location: &Location,
        cancel: &CancelToken,
        emit: &mut dyn FnMut(ProviderEntry) -> io::Result<()>,
    ) -> io::Result<ListSummary>;
}

pub struct FilesystemProvider;

impl LocationProvider for FilesystemProvider {
    fn list(
        &self,
        location: &Location,
        cancel: &CancelToken,
        emit: &mut dyn FnMut(ProviderEntry) -> io::Result<()>,
    ) -> io::Result<ListSummary> {
        let path = location.filesystem_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "This is not a filesystem location.",
            )
        })?;
        if let Some(reason) = classify(path).unsupported_reason() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, reason));
        }
        let check = || {
            if cancel.is_cancelled() {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Directory listing cancelled.",
                ))
            } else {
                Ok(())
            }
        };
        check()?;
        let mut summary = ListSummary::default();
        for item in fs::read_dir(crate::path::os_path(path))? {
            check()?;
            match item.and_then(|entry| Entry::from_dir_entry_in(&entry, path)) {
                Ok(entry) => emit(ProviderEntry::Filesystem(entry))?,
                Err(_) => summary.skipped += 1,
            }
        }
        check()?;
        Ok(summary)
    }
}
