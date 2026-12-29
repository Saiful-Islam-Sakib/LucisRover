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

mod merge;
mod recovery;
pub use merge::ItemKeys;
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
    /// In merging mode, the JSON last loaded or saved: the base of a three-way merge when another
    /// process saved the file meanwhile. `None` keeps the strict mode, which refuses that save.
    merge: Option<serde_json::Value>,
    /// Lists a merge combines item by item; every other list is taken whole.
    lists: ItemKeys,
    reloaded: bool,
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
            merge: None,
            lists: &[],
            reloaded: false,
        })
    }

    /// Like [`open`](Self::open), in merging mode, and a damaged file is not an error: it is moved
    /// aside (never deleted) and the last good copy (`<name>.bak`) or `missing` is loaded and saved
    /// back. Returns a notice saying so when that happened.
    pub fn open_recovering(
        path: &Path,
        limit: u64,
        missing: T,
    ) -> io::Result<(Self, Option<String>)>
    where
        T: Clone,
    {
        let recovery = recovery::recovery_path(&Self::absolute_path(path)?)?;
        if fs::symlink_metadata(os_path(&recovery)).is_ok() {
            // A leftover from the old recovery window: keep it, but out of the way of saving.
            let parent = recovery
                .parent()
                .ok_or_else(|| io::Error::other("The configuration has no parent folder."))?;
            let _lock = writer_lock_waiting(parent, Duration::from_secs(2))?;
            fs::rename(
                os_path(&recovery),
                os_path(&recovery::archive_name(&recovery, "kept")?),
            )?;
        }
        match Self::open(path, limit, missing.clone()) {
            Ok(store) => {
                let store = store.merging()?;
                store.keep_good_copy();
                Ok((store, None))
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                let path = Self::absolute_path(path)?;
                let parent = path
                    .parent()
                    .ok_or_else(|| io::Error::other("The configuration has no parent folder."))?;
                let aside = {
                    let _lock = writer_lock_waiting(parent, Duration::from_secs(2))?;
                    let aside = recovery::archive_name(&path, "damaged")?;
                    fs::rename(os_path(&path), os_path(&aside))?;
                    aside
                };
                let good = read_bytes(&good_copy_path(&path)?, limit)
                    .ok()
                    .flatten()
                    .and_then(|bytes| decode::<T>(&bytes).ok());
                let source = if good.is_some() {
                    "the last good copy was loaded"
                } else {
                    "the defaults were loaded"
                };
                let mut store = Self::open(&path, limit, good.unwrap_or(missing))?.merging()?;
                store.edit()?;
                let kept = aside
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Ok((
                    store,
                    Some(format!(
                        "{name} couldn't be read ({error}), so {source}. The damaged file was kept as {kept}."
                    )),
                ))
            }
            Err(error) => Err(error),
        }
    }

    /// Turns on merging mode: a save after another process changed the file merges both sides'
    /// changes instead of failing.
    pub fn merging(mut self) -> io::Result<Self> {
        self.merge = Some(serde_json::to_value(&self.value).map_err(io::Error::other)?);
        Ok(self)
    }

    /// Merges the given lists item by item, keyed by each item's identity, instead of whole.
    pub fn merging_items(mut self, lists: ItemKeys) -> Self {
        self.lists = lists;
        self
    }

    /// In merging mode with nothing unsaved, loads the file if another process changed it.
    /// Returns whether the value changed; a damaged or missing file is left for the next save.
    pub fn refresh(&mut self) -> io::Result<bool> {
        if self.merge.is_none() || self.is_dirty() {
            return Ok(false);
        }
        let Some(bytes) = read_bytes(&self.path, self.limit)? else {
            return Ok(false);
        };
        let hash = blake3::hash(&bytes);
        if Some(hash) == self.base {
            return Ok(false);
        }
        self.value = decode(&bytes)?;
        self.merge = Some(serde_json::from_slice(&bytes).map_err(io::Error::other)?);
        self.base = Some(hash);
        self.reloaded = true;
        Ok(true)
    }

    /// Whether a save merged in, or [`refresh`](Self::refresh) loaded, another process's changes
    /// since the last call: the owner's copy of the value should then be replaced by [`value`](Self::value).
    pub fn take_reloaded(&mut self) -> bool {
        std::mem::take(&mut self.reloaded)
    }

    /// Puts this process's unsaved edits on top of the file another process saved.
    fn rebase_onto_disk(&mut self, current: Option<blake3::Hash>) -> io::Result<()> {
        let Some(base) = self.merge.take() else {
            return Err(io::Error::other(
                "The configuration changed outside this loaded snapshot. The newer file was kept; reload or recover it before saving.",
            ));
        };
        // Only a file this version can read is merged; anything else is kept aside, not merged.
        let theirs = read_bytes(&self.path, self.limit)?
            .filter(|bytes| decode::<T>(bytes).is_ok())
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let Some(theirs) = theirs else {
            // Removed, or unreadable: this process's state replaces it (an unreadable file is kept aside).
            if current.is_some() {
                fs::rename(
                    os_path(&self.path),
                    os_path(&recovery::archive_name(&self.path, "damaged")?),
                )?;
            }
            self.base = None;
            self.merge = Some(base);
            return Ok(());
        };
        let mine = serde_json::to_value(&self.value).map_err(io::Error::other)?;
        let merged = merge::merge3(&base, &mine, &theirs, self.lists);
        if let Ok(value) = serde_json::from_value::<T>(merged) {
            self.value = value;
        }
        self.base = current;
        self.merge = Some(theirs);
        self.reloaded = true;
        Ok(())
    }

    fn keep_good_copy(&self) {
        let Ok(Some(bytes)) = read_bytes(&self.path, self.limit) else {
            return;
        };
        // shortcut: no good copy above 1 MiB (the undo history), so its saves don't double their
        // disk work; a damaged large file is still kept aside. Revisit if large files need one.
        if bytes.len() > GOOD_COPY_LIMIT {
            return;
        }
        let Ok(copy) = good_copy_path(&self.path) else {
            return;
        };
        if read_bytes(&copy, self.limit).ok().flatten().as_deref() != Some(&bytes[..]) {
            // Best effort: a missing good copy only weakens recovery from a later damaged file.
            let _ = publish_bytes(&copy, &bytes, true, || {}, || Ok(()), thread::sleep);
        }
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
        let mut bytes = encode(&self.value, self.limit)?;
        let mut wanted = blake3::hash(&bytes);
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
            self.rebase_onto_disk(current)?;
            bytes = encode(&self.value, self.limit)?;
            wanted = blake3::hash(&bytes);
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
        if self.merge.is_some() {
            self.merge = Some(serde_json::from_slice(&bytes).map_err(io::Error::other)?);
            self.keep_good_copy();
        }
        Ok(())
    }
}

/// Puts the edits made from `base` to `mine` on top of `theirs`, as a save merges them.
pub fn merge_values<T: DeserializeOwned + Serialize>(
    base: &T,
    mine: &T,
    theirs: &T,
    lists: ItemKeys,
) -> io::Result<T> {
    let json = |value: &T| serde_json::to_value(value).map_err(io::Error::other);
    serde_json::from_value(merge::merge3(
        &json(base)?,
        &json(mine)?,
        &json(theirs)?,
        lists,
    ))
    .map_err(io::Error::other)
}

const GOOD_COPY_LIMIT: usize = 1024 * 1024;

fn good_copy_path(path: &Path) -> io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::other("The configuration has no filename."))?
        .to_os_string();
    name.push(".bak");
    Ok(path.with_file_name(name))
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
