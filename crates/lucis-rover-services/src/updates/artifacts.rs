use super::valid_version;
use crate::persistence::{JsonStore, lock_directory_writes};
use lucis_rover_platform::{
    fs::{FileIdentity, FileReference},
    sync::NamedMutex,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

pub(super) const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
pub(super) const MAX_EXPANDED: u64 = 4 * 1024 * 1024 * 1024;
pub(super) const MAX_ENTRIES: usize = 4096;
pub(super) const MAX_RECEIPTS: usize = 128;
const MAX_TRACKED: usize = 8192;
const MAX_METADATA: u64 = 4 * 1024 * 1024;
pub(super) const RECEIPTS: &str = "update-artifacts.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub(super) version: u32,
    pub(super) receipts: Vec<Receipt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) version: String,
    pub(super) stage: String,
    pub(super) directory: FileIdentity,
    pub(super) entries: Vec<Entry>,
    pub(super) ready: bool,
    pub(super) published: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) usage: Option<UseContract>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) retiring: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UseContract {
    pub(super) resource: FileIdentity,
    pub(super) application: Entry,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    #[serde(with = "lucis_rover_core::path_serde")]
    pub(super) path: PathBuf,
    pub(super) identity: FileIdentity,
    pub(super) directory: bool,
    pub(super) digest: Option<String>,
}

impl Entry {
    fn valid(&self) -> bool {
        relative(&self.path)
            && if self.directory {
                self.digest.is_none()
            } else {
                self.digest.as_ref().is_some_and(|digest| {
                    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            }
    }
}

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn relative(path: &Path) -> bool {
    let components: Vec<_> = path.components().collect();
    !components.is_empty()
        && components.len() <= 64
        && components.iter().all(|component| {
            matches!(component, Component::Normal(name) if !name.as_encoded_bytes().iter().any(|byte| matches!(*byte, 0 | b':')))
        })
}

impl State {
    fn validate(&self) -> io::Result<()> {
        if self.version != 1 || self.receipts.len() > MAX_RECEIPTS {
            return Err(invalid(
                "Update artifact metadata has an unsupported version or too many receipts.",
            ));
        }
        let mut stages = HashSet::new();
        let mut total = 0usize;
        for receipt in &self.receipts {
            let stage_id = receipt
                .stage
                .strip_prefix(".update-")
                .and_then(|name| name.strip_suffix(".partial"));
            if !valid_version(&receipt.version)
                || !stage_id.is_some_and(|id| {
                    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                || !stages.insert(&receipt.stage)
                || (receipt.published && !receipt.ready)
                || receipt.retiring && (!receipt.ready || receipt.usage.is_none())
                || receipt.usage.as_ref().is_some_and(|usage| {
                    !receipt.ready
                        || !usage.application.valid()
                        || usage.application.directory
                        || usage.application.path.components().count() != 1
                        || usage.resource == usage.application.identity
                })
                || receipt.entries.len() > MAX_ENTRIES
            {
                return Err(invalid(
                    "Update artifact metadata contains an invalid receipt.",
                ));
            }
            total = total
                .checked_add(receipt.entries.len())
                .ok_or_else(|| invalid("Update artifact counts overflowed."))?;
            let mut paths = HashSet::new();
            for entry in &receipt.entries {
                if !entry.valid() || !paths.insert(&entry.path) {
                    return Err(invalid(
                        "Update artifact metadata contains an invalid file receipt.",
                    ));
                }
                if let Some(parent) = entry.path.parent()
                    && !parent.as_os_str().is_empty()
                    && !receipt
                        .entries
                        .iter()
                        .any(|entry| entry.directory && entry.path == parent)
                {
                    return Err(invalid(
                        "An update artifact's directory receipt is missing.",
                    ));
                }
            }
        }
        if total > MAX_TRACKED {
            return Err(invalid(
                "Update artifact metadata exceeds its tracked-file limit.",
            ));
        }
        Ok(())
    }
}

pub(super) struct Artifacts {
    pub(super) root: PathBuf,
    pub(super) store: JsonStore<State>,
    _app_pin: FileReference,
    _root_pin: FileReference,
    _writes: NamedMutex,
}

pub(super) fn pin_directory(
    path: &Path,
    expected: Option<FileIdentity>,
) -> io::Result<FileReference> {
    let pinned = FileReference::open_snapshot(path)?;
    if !pinned.metadata()?.is_dir() || expected.is_some_and(|id| id != pinned.identity()) {
        return Err(invalid(format!(
            "The update directory changed: {}. Its contents were kept.",
            path.display()
        )));
    }
    // Validate the ordinary entry while the snapshot excludes reparse writers and renames.
    drop(pinned.pin_path(path)?);
    Ok(pinned)
}

impl Artifacts {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        let root_pin = FileReference::open(root)?.pin_path(root)?;
        let writes = lock_directory_writes(root)?;
        let app = root.join("app");
        let app_pin = FileReference::open(&app)?.pin_path(&app)?;
        if !root_pin.metadata()?.is_dir() || !app_pin.metadata()?.is_dir() {
            return Err(invalid(
                "The update root and app directory must be ordinary directories.",
            ));
        }
        let store = JsonStore::open(
            &root.join(RECEIPTS),
            MAX_METADATA,
            State {
                version: 1,
                receipts: Vec::new(),
            },
        )?;
        store.value().validate()?;
        if store.recovery()?.is_some() {
            return Err(invalid(
                "Update artifact metadata has a pending recovery snapshot; both inputs were kept.",
            ));
        }
        Ok(Self {
            root: root.to_path_buf(),
            store,
            _app_pin: app_pin,
            _root_pin: root_pin,
            _writes: writes,
        })
    }

    pub(super) fn save(&mut self) -> io::Result<()> {
        self.store.value().validate()?;
        self.store.save().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Couldn't save update artifact receipts: {error}"),
            )
        })
    }

    pub(super) fn forget(&mut self, index: usize) -> io::Result<()> {
        self.store.edit()?.receipts.remove(index);
        self.save()
    }
}

pub(super) fn file_digest(reference: &FileReference) -> io::Result<String> {
    let mut reader = reference.read_snapshot()?;
    if !reader.metadata()?.is_file() || reader.metadata()?.len() > MAX_FILE {
        return Err(invalid(
            "The update file is not ordinary or exceeds its size limit.",
        ));
    }
    let mut hash = blake3::Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > MAX_FILE {
            return Err(invalid("The update file grew beyond its size limit."));
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub(super) fn pin_parents(
    root: &Path,
    entry: &Entry,
    directories: &BTreeMap<&Path, FileIdentity>,
) -> io::Result<Vec<FileReference>> {
    let mut pins = Vec::new();
    let mut path = entry.path.parent();
    while let Some(parent) = path.filter(|path| !path.as_os_str().is_empty()) {
        let expected = directories
            .get(parent)
            .ok_or_else(|| invalid("The parent directory's creation receipt is missing."))?;
        pins.push(pin_directory(&root.join(parent), Some(*expected))?);
        path = parent.parent();
    }
    Ok(pins)
}

pub(super) fn verify_tree(root: &Path, receipt: &Receipt) -> io::Result<()> {
    let _root = pin_directory(root, Some(receipt.directory))?;
    let directories = receipt
        .entries
        .iter()
        .filter(|entry| entry.directory)
        .map(|entry| (entry.path.as_path(), entry.identity))
        .collect();
    for entry in &receipt.entries {
        let _parents = pin_parents(root, entry, &directories)?;
        let path = root.join(&entry.path);
        if entry.directory {
            pin_directory(&path, Some(entry.identity))?;
        } else {
            let reference = FileReference::open_source(&path)?;
            drop(reference.pin_path(&path)?);
            if reference.identity() != entry.identity
                || Some(file_digest(&reference)?) != entry.digest
            {
                return Err(invalid(format!(
                    "The created update file changed: {}.",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}
