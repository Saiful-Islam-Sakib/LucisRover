use super::*;
use serde::Deserialize;

const VERSION: u32 = 1;
const MAX_OVERHEAD: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) struct Recovery<T> {
    version: u32,
    #[serde(with = "lucis_rover_core::path_serde")]
    source: PathBuf,
    base: Option<String>,
    pub(crate) pending: T,
}

impl<T: DeserializeOwned + Serialize> JsonStore<T> {
    pub(crate) fn recovery_path(&self) -> io::Result<PathBuf> {
        let mut name = self
            .path
            .file_name()
            .ok_or_else(|| io::Error::other("The configuration has no filename."))?
            .to_os_string();
        name.push(".recovery.json");
        Ok(self.path.with_file_name(name))
    }

    pub(crate) fn recovery(&self) -> io::Result<Option<Recovery<T>>> {
        let recovery: Option<Recovery<T>> =
            read_bytes(&self.recovery_path()?, self.recovery_limit()?)?
                .as_deref()
                .map(decode)
                .transpose()?;
        if let Some(recovery) = &recovery
            && (recovery.version != VERSION
                || !recovery.source.is_absolute()
                || recovery.source.file_name().is_none()
                || recovery.base.as_ref().is_some_and(|base| {
                    base.len() != 64 || !base.bytes().all(|byte| byte.is_ascii_hexdigit())
                }))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The configuration recovery snapshot is invalid or uses an unsupported version. Both files were kept.",
            ));
        }
        Ok(recovery)
    }

    pub(crate) fn export_recovery(&mut self) -> io::Result<PathBuf> {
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
                publish_bytes(&path, &bytes, false, || {})?;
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
        self.limit
            .checked_add(MAX_OVERHEAD)
            .ok_or_else(|| io::Error::other("The configuration recovery size limit overflowed."))
    }
}
