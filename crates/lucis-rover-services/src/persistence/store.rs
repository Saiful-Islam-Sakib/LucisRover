use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use lucis_rover_platform::{
    fs::{CreatedEntry, FileReference, os_path},
    sync::NamedMutex,
};
use serde::{Serialize, de::DeserializeOwned};

use super::{decode, read_bytes};

mod recovery;
pub(super) use recovery::archive_name;
pub use recovery::{Recovery, RecoverySnapshot, ResolutionFiles};

#[derive(Clone)]
pub struct JsonStore<T> {
    path: PathBuf,
    limit: u64,
    value: T,
    base: Option<blake3::Hash>,
    unconfirmed: Option<blake3::Hash>,
    revision: u64,
    saved_revision: u64,
}

impl<T: DeserializeOwned + Serialize> JsonStore<T> {
    pub fn open(path: &Path, limit: u64, missing: T) -> io::Result<Self> {
        let path = Self::absolute_path(path)?;
        let bytes = read_bytes(&path, limit)?;
        let value = bytes.as_deref().map(decode).transpose()?.unwrap_or(missing);
        Ok(Self {
            path,
            limit,
            value,
            base: bytes.as_deref().map(blake3::hash),
            unconfirmed: None,
            revision: 0,
            saved_revision: 0,
        })
    }

    fn absolute_path(path: &Path) -> io::Result<PathBuf> {
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()?.join(path)
        };
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The configuration requires an unambiguous absolute filename.",
            ));
        }
        Ok(path)
    }

    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn edit(&mut self) -> io::Result<&mut T> {
        self.revision = self.revision.checked_add(1).ok_or_else(|| {
            io::Error::other(
                "The configuration revision limit was reached; changes were not applied.",
            )
        })?;
        Ok(&mut self.value)
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_revision != self.revision
    }

    pub fn capture(&mut self, value: &T) -> io::Result<()>
    where
        T: Clone + PartialEq,
    {
        if self.value != *value || (self.base.is_none() && !self.is_dirty()) {
            *self.edit()? = value.clone();
        }
        Ok(())
    }

    /// Serializes cooperating writers and rejects changed snapshots; this is not native CAS.
    pub fn save(&mut self) -> io::Result<()> {
        self.save_with_lock_wait(Duration::from_secs(2), |_| {}, thread::sleep)
    }

    #[cfg(test)]
    fn save_using(&mut self, after_publish: impl FnOnce(&Path)) -> io::Result<()> {
        self.save_with_lock_wait(Duration::ZERO, after_publish, thread::sleep)
    }

    fn save_with_lock_wait(
        &mut self,
        wait: Duration,
        after_publish: impl FnOnce(&Path),
        pause: impl FnMut(Duration),
    ) -> io::Result<()> {
        if !self.is_dirty() {
            return Ok(());
        }
        let bytes = encode(&self.value, self.limit)?;
        let wanted = blake3::hash(&bytes);
        let parent = self.path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The configuration has no parent folder.",
            )
        })?;
        fs::create_dir_all(os_path(parent))?;
        let _lock = writer_lock_waiting(parent, wait)?;
        if self.recovery()?.is_some() {
            return Err(io::Error::other(
                "A configuration recovery snapshot exists. Resolve it explicitly before saving; both files were kept.",
            ));
        }
        let current = read_bytes(&self.path, self.limit)?
            .as_deref()
            .map(blake3::hash);
        if current == self.unconfirmed && self.unconfirmed.is_some() {
            self.base = current;
            self.unconfirmed = None;
            if current == Some(wanted) {
                self.saved_revision = self.revision;
                return Ok(());
            }
        }
        if current != self.base {
            return Err(io::Error::other(
                "The configuration changed outside this loaded snapshot. The newer file was kept; reload or recover it before saving.",
            ));
        }
        let recovery = self.recovery_path()?;
        let path = &self.path;
        let expected = self.base;
        let limit = self.limit;
        let unconfirmed = &mut self.unconfirmed;
        publish_bytes(
            path,
            &bytes,
            expected.is_some(),
            || *unconfirmed = Some(wanted),
            || {
                match FileReference::open(&recovery) {
                    Ok(_) => {
                        return Err(io::Error::other(
                            "A configuration recovery entry appeared during publication. Both files were kept; review recovery before saving.",
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                if read_bytes(path, limit)?.as_deref().map(blake3::hash) != expected {
                    return Err(io::Error::other(
                        "The configuration changed while publication was blocked. The newer file was kept; reload or recover it before saving.",
                    ));
                }
                Ok(())
            },
            pause,
        )?;
        after_publish(&self.path);
        let confirmed = read_bytes(&self.path, self.limit)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "The configuration may have been published, but readback failed: {error}. In-memory changes were kept; retry saving without replaying the original action."
                    ),
                )
            })?
            .as_deref()
            .map(blake3::hash);
        if confirmed != Some(wanted) {
            return Err(io::Error::other(
                "The configuration publication could not be confirmed. In-memory changes were kept; retry saving without replaying the original action.",
            ));
        }
        self.base = confirmed;
        self.unconfirmed = None;
        self.saved_revision = self.revision;
        Ok(())
    }
}

fn encode(value: &impl Serialize, limit: u64) -> io::Result<Vec<u8>> {
    let mut writer = LimitedWriter {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer_pretty(&mut writer, value).map_err(|error| {
        io::Error::other(format!(
            "Couldn't encode the configuration within its {limit}-byte limit ({:?}); the existing file was kept.",
            error.classify()
        ))
    })?;
    Ok(writer.bytes)
}

fn publish_bytes(
    path: &Path,
    bytes: &[u8],
    replace: bool,
    before_publish: impl FnOnce(),
    mut before_retry: impl FnMut() -> io::Result<()>,
    mut pause: impl FnMut(Duration),
) -> io::Result<()> {
    let (mut created, staging) = stage(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "Couldn't create configuration staging for {}: {error}",
                path.display()
            ),
        )
    })?;
    if let Err(error) = created
        .file_mut()
        .write_all(bytes)
        .and_then(|()| created.file_mut().sync_all())
    {
        return Err(cleanup_error(
            io::Error::new(
                error.kind(),
                format!(
                    "Couldn't write and flush configuration staging {}: {error}",
                    staging.display()
                ),
            ),
            created.discard(),
        ));
    }
    let reference = match FileReference::from_file(created.file_mut()) {
        Ok(reference) => reference,
        Err(error) => return Err(cleanup_error(error, created.discard())),
    };
    before_publish();
    let published = created.publish_with_retry(path, replace, |delay| {
        pause(delay);
        before_retry()
    });
    let published = published.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "Couldn't publish configuration staging {} at {}: {error}",
                staging.display(),
                path.display()
            ),
        )
    });
    drop(created);
    if let Err(error) = published {
        // Only remove the still-matching staging entry, never the published name.
        return Err(cleanup_error(error, reference.remove_at(&staging)));
    }
    Ok(())
}

fn writer_lock(parent: &Path) -> io::Result<NamedMutex> {
    writer_lock_waiting(parent, Duration::ZERO)
}

/// Holds the store's cooperating directory lock across a same-thread transaction.
pub fn lock_directory_writes(parent: &Path) -> io::Result<NamedMutex> {
    writer_lock_waiting(parent, Duration::from_secs(2))
}

fn writer_lock_waiting(parent: &Path, wait: Duration) -> io::Result<NamedMutex> {
    let parent = FileReference::open(parent)?.identity();
    let sid = blake3::hash(lucis_rover_platform::identity::current_user_sid()?.as_bytes());
    let id: String = parent
        .file
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    NamedMutex::acquire(
        &format!(r"Global\LucisRoverJson-{sid}-{:016x}-{id}", parent.volume),
        wait,
    )
}

fn stage(path: &Path) -> io::Result<(CreatedEntry, PathBuf)> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "The configuration has no parent folder.",
        )
    })?;
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "The configuration has no filename.",
        )
    })?;
    for _ in 0..16 {
        let random = lucis_rover_platform::random::bytes::<16>()?;
        let mut temporary = name.to_os_string();
        temporary.push(".tmp-");
        for byte in random {
            temporary.push(format!("{byte:02x}"));
        }
        let path = parent.join(temporary);
        match CreatedEntry::create_file(&path) {
            Ok(created) => return Ok((created, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Couldn't reserve a unique configuration staging file; existing files were kept.",
    ))
}

fn cleanup_error(error: io::Error, cleanup: io::Result<()>) -> io::Error {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => io::Error::new(
            error.kind(),
            format!(
                "{error} The owned staging entry could not be cleaned: {cleanup}. Its output may remain; it was not removed by an unguarded path."
            ),
        ),
    }
}

struct LimitedWriter {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for LimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = self.bytes.len() as u64;
        if bytes.len() as u64 > self.limit.saturating_sub(length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The encoded configuration exceeds its write limit.",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
