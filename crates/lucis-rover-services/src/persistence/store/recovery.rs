use super::super::read_file;
use super::*;
use serde::Deserialize;

const VERSION: u32 = 1;
const MAX_OVERHEAD: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub struct Recovery<T> {
    version: u32,
    #[serde(with = "lucis_rover_core::path_serde")]
    source: PathBuf,
    base: Option<String>,
    pub pending: T,
}

impl<T: DeserializeOwned + Serialize> JsonStore<T> {
    /// Retains undecodable input for explicit review, never for ordinary saving.
    pub fn review_unloaded(
        path: &Path,
        limit: u64,
        live: T,
    ) -> io::Result<(Self, RecoverySnapshot<T>)>
    where
        T: Clone,
    {
        let path = Self::absolute_path(path)?;
        let bytes = read_bytes(&path, limit)?;
        let store = Self {
            path,
            limit,
            value: live.clone(),
            base: bytes.as_deref().map(blake3::hash),
            unconfirmed: None,
            revision: 0,
            saved_revision: 0,
            merge: None,
            lists: &[],
            reloaded: false,
        };
        let snapshot = store.recovery_snapshot(live)?;
        Ok((store, snapshot))
    }

    pub fn recovery_path(&self) -> io::Result<PathBuf> {
        recovery_path(&self.path)
    }

    pub fn recovery(&self) -> io::Result<Option<Recovery<T>>> {
        read_bytes(&self.recovery_path()?, self.recovery_limit()?)?
            .as_deref()
            .map(decode_recovery)
            .transpose()
    }
}

pub struct RecoverySnapshot<T> {
    pub live: T,
    pub saved: Result<Option<T>, String>,
    pub recovered: Result<Option<T>, String>,
    pub origin: Option<PathBuf>,
    path: PathBuf,
    revision: u64,
    primary: Option<RetainedFile>,
    recovery: Option<RetainedFile>,
}

#[derive(Debug)]
pub struct ResolutionFiles {
    pub primary: Option<PathBuf>,
    pub recovery: PathBuf,
    pub live: PathBuf,
}

struct RetainedFile {
    reference: FileReference,
    hash: blake3::Hash,
}

impl RetainedFile {
    fn open(path: &Path, limit: u64) -> io::Result<Option<(Self, Vec<u8>)>> {
        let reference = match FileReference::open_source(path) {
            Ok(reference) => reference,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let bytes = read_file(reference.read_snapshot()?, limit)?;
        Ok(Some((
            Self {
                reference,
                hash: blake3::hash(&bytes),
            },
            bytes,
        )))
    }
}

impl<T: DeserializeOwned + Serialize> JsonStore<T> {
    /// Loads a valid recovery without claiming the primary was readable or repaired.
    pub fn open_recovery(path: &Path, limit: u64) -> io::Result<Self> {
        let path = Self::absolute_path(path)?;
        let primary = read_bytes(&path, limit)?;
        let bytes = read_bytes(&recovery_path(&path)?, recovery_limit(limit)?)?
            .ok_or_else(|| io::Error::other("There is no configuration recovery snapshot."))?;
        let recovery: Recovery<T> = decode_recovery(&bytes)?;
        Ok(Self {
            path,
            limit,
            value: recovery.pending,
            base: primary.as_deref().map(blake3::hash),
            unconfirmed: None,
            revision: 0,
            saved_revision: 0,
            merge: None,
            lists: &[],
            reloaded: false,
        })
    }

    pub fn recovery_snapshot(&self, live: T) -> io::Result<RecoverySnapshot<T>> {
        encode(&live, self.limit)?;
        let primary = RetainedFile::open(&self.path, self.limit)?;
        let recovery = RetainedFile::open(&self.recovery_path()?, self.recovery_limit()?)?;
        let saved = primary
            .as_ref()
            .map(|(_, bytes)| decode(bytes))
            .transpose()
            .map_err(|error| error.to_string());
        let decoded = recovery
            .as_ref()
            .map(|(_, bytes)| decode_recovery::<T>(bytes))
            .transpose();
        let origin = decoded
            .as_ref()
            .ok()
            .and_then(|recovery| recovery.as_ref().map(|recovery| recovery.source.clone()));
        Ok(RecoverySnapshot {
            live,
            saved,
            recovered: decoded
                .map(|recovery| recovery.map(|recovery| recovery.pending))
                .map_err(|error| error.to_string()),
            origin,
            path: self.path.clone(),
            revision: self.revision,
            primary: primary.map(|(file, _)| file),
            recovery: recovery.map(|(file, _)| file),
        })
    }

    pub fn resolve_snapshot(
        &mut self,
        snapshot: RecoverySnapshot<T>,
        selected: T,
    ) -> io::Result<ResolutionFiles> {
        self.resolve_snapshot_using(snapshot, selected, |_| {})
    }

    /// Preserves the selected JSON bytes exactly, including formatting used by recovery hashes.
    pub fn resolve_bytes(
        &mut self,
        snapshot: RecoverySnapshot<T>,
        selected: &[u8],
    ) -> io::Result<ResolutionFiles> {
        if selected.len() as u64 > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The selected configuration exceeds its byte limit; no input was archived.",
            ));
        }
        let value = decode(selected)?;
        self.resolve_encoded_snapshot(snapshot, value, |_, _| Ok(selected.to_vec()), |_| {})
    }

    pub(super) fn resolve_snapshot_using(
        &mut self,
        snapshot: RecoverySnapshot<T>,
        selected: T,
        after_archive: impl FnOnce(&Path),
    ) -> io::Result<ResolutionFiles> {
        self.resolve_encoded_snapshot(snapshot, selected, encode, after_archive)
    }

    fn resolve_encoded_snapshot(
        &mut self,
        snapshot: RecoverySnapshot<T>,
        selected: T,
        encode_selected: impl FnOnce(&T, u64) -> io::Result<Vec<u8>>,
        after_archive: impl FnOnce(&Path),
    ) -> io::Result<ResolutionFiles> {
        if snapshot.path != self.path || snapshot.revision != self.revision {
            return Err(io::Error::other(
                "The live configuration changed after review. Reopen recovery; no input was archived.",
            ));
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| io::Error::other("The configuration revision limit was reached."))?;
        let selected_bytes = encode_selected(&selected, self.limit)?;
        let retained_bytes = encode(
            &Recovery {
                version: VERSION,
                source: self.path.clone(),
                base: self.base.map(|base| base.to_hex().to_string()),
                pending: &snapshot.live,
            },
            self.recovery_limit()?,
        )?;
        let marker = self.recovery_path()?;
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("The configuration has no parent folder."))?;
        fs::create_dir_all(os_path(parent))?;
        let _lock = writer_lock(parent)?;
        unchanged(snapshot.primary.as_ref(), &self.path)?;
        unchanged(snapshot.recovery.as_ref(), &marker)?;

        let live_archive = archive_name(&self.path, "live-recovery")?;
        publish_confirmed(&live_archive, &retained_bytes, self.recovery_limit()?)?;
        let mut primary_archive = None;
        let mut recovery_archive = None;
        let result = (|| {
            let recovery = match snapshot.recovery {
                Some(recovery) => recovery,
                None => publish_confirmed(&marker, &retained_bytes, self.recovery_limit()?)?,
            };
            if let Some(primary) = snapshot.primary {
                let path = archive_name(&self.path, "saved-recovery")?;
                primary.reference.move_at_no_replace(&self.path, &path)?;
                primary_archive = Some(path);
            }
            after_archive(&self.path);
            let published = publish_confirmed(&self.path, &selected_bytes, self.limit)?;
            // Keep the new primary undeletable until its recovery inhibitor is archived.
            let _reader = published.reference.read_snapshot()?;
            if !published.reference.matches_path(&self.path)? {
                return Err(io::Error::other("The resolved configuration was replaced."));
            }
            let archived = archive_name(&marker, "resolved")?;
            recovery.reference.move_at_no_replace(&marker, &archived)?;
            recovery_archive = Some(archived);
            Ok(())
        })();
        if let Err(error) = result {
            let primary = primary_archive.as_ref().map_or_else(
                || "not moved".into(),
                |path: &PathBuf| path.display().to_string(),
            );
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "Configuration recovery stopped: {error}. Live state was preserved at {}; original primary: {primary}. Recovery files were not deleted; reopen review before retrying. No foreign collision was replaced.",
                    live_archive.display()
                ),
            ));
        }
        let recovery_archive = recovery_archive.ok_or_else(|| {
            io::Error::other(
                "The recovery marker archive was not acknowledged; retained files require review.",
            )
        })?;
        self.value = selected;
        self.base = Some(blake3::hash(&selected_bytes));
        self.unconfirmed = None;
        self.revision = next_revision;
        self.saved_revision = next_revision;
        Ok(ResolutionFiles {
            primary: primary_archive,
            recovery: recovery_archive,
            live: live_archive,
        })
    }
}

pub(super) fn recovery_path(path: &Path) -> io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::other("The configuration has no filename."))?
        .to_os_string();
    name.push(".recovery.json");
    Ok(path.with_file_name(name))
}

fn recovery_limit(limit: u64) -> io::Result<u64> {
    limit
        .checked_add(MAX_OVERHEAD)
        .ok_or_else(|| io::Error::other("The configuration recovery size limit overflowed."))
}

fn decode_recovery<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<Recovery<T>> {
    let recovery: Recovery<T> = decode(bytes)?;
    if recovery.version != VERSION
        || !recovery.source.is_absolute()
        || recovery.source.file_name().is_none()
        || recovery.base.as_ref().is_some_and(|base| {
            base.len() != 64 || !base.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The configuration recovery snapshot is invalid or uses an unsupported version. Both files were kept.",
        ));
    }
    Ok(recovery)
}

fn unchanged(expected: Option<&RetainedFile>, path: &Path) -> io::Result<()> {
    let matches = match expected {
        Some(file) => file.reference.matches_path(path)?,
        None => match FileReference::open(path) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(error),
        },
    };
    if !matches {
        return Err(io::Error::other(
            "A reviewed configuration entry was replaced. Reopen recovery; no input was archived.",
        ));
    }
    Ok(())
}

fn publish_confirmed(path: &Path, bytes: &[u8], limit: u64) -> io::Result<RetainedFile> {
    publish_bytes(path, bytes, false, || {}, || Ok(()), std::thread::sleep)?;
    let (file, _) = RetainedFile::open(path, limit)?
        .ok_or_else(|| io::Error::other("The published recovery file disappeared."))?;
    if file.hash != blake3::hash(bytes) || !file.reference.matches_path(path)? {
        return Err(io::Error::other(
            "The recovery publication could not be confirmed. Existing files were kept.",
        ));
    }
    Ok(file)
}

pub(in crate::persistence) fn archive_name(path: &Path, kind: &str) -> io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::other("The configuration archive has no filename."))?
        .to_os_string();
    name.push(format!(".{kind}-"));
    for byte in lucis_rover_platform::random::bytes::<16>()? {
        name.push(format!("{byte:02x}"));
    }
    name.push(".json");
    Ok(path.with_file_name(name))
}

impl<T: DeserializeOwned + Serialize> JsonStore<T> {
    pub fn export_recovery(&mut self) -> io::Result<PathBuf> {
        self.export_recovery_using(|_| {})
    }

    pub(super) fn export_recovery_using(
        &mut self,
        after_publish: impl FnOnce(&Path),
    ) -> io::Result<PathBuf> {
        if !self.is_dirty() {
            return Err(io::Error::other(
                "There are no pending configuration changes to recover.",
            ));
        }
        let recovery = Recovery {
            version: VERSION,
            source: self.path.clone(),
            base: self.base.map(|base| base.to_hex().to_string()),
            pending: &self.value,
        };
        let limit = self.recovery_limit()?;
        let bytes = encode(&recovery, limit)?;
        let wanted = blake3::hash(&bytes);
        let path = self.recovery_path()?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("The recovery snapshot has no parent folder."))?;
        fs::create_dir_all(os_path(parent))?;
        let _lock = writer_lock(parent)?;
        match read_bytes(&path, limit)? {
            Some(current) if blake3::hash(&current) == wanted => {}
            Some(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "A different configuration recovery snapshot already exists. It was kept; resolve that snapshot before exporting another.",
                ));
            }
            None => {
                publish_bytes(&path, &bytes, false, || {}, || Ok(()), std::thread::sleep)?;
                after_publish(&path);
                let confirmed = read_bytes(&path, limit).map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                            "The recovery snapshot may have been published, but readback failed: {error}. Pending changes were kept; closing is still blocked."
                        ),
                    )
                })?;
                if confirmed.as_deref().map(blake3::hash) != Some(wanted) {
                    return Err(io::Error::other(
                        "The recovery snapshot could not be confirmed. Pending changes were kept; closing is still blocked.",
                    ));
                }
            }
        }
        Ok(path)
    }

    fn recovery_limit(&self) -> io::Result<u64> {
        recovery_limit(self.limit)
    }
}
