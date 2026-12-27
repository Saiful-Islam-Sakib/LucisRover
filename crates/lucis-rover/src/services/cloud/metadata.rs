use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Conn, FILE};
use crate::{platform::dirs::AppDirs, services::stores::json::JsonStore};

mod changes;
pub use changes::{Change, ChangeRecord, Receipt, Resolution};
mod recovery;
pub use recovery::{RecoveryReview, SnapshotChoice};
pub(crate) use recovery::{ResolutionWork, SnapshotResolution};

const VERSION: u32 = 1;
const CHANGE_VERSION: u32 = 2;
const RECONCILIATION_VERSION: u32 = 3;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    version: u32,
    conns: Vec<Conn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change: Option<ChangeRecord>,
}

#[derive(Clone)]
pub struct Metadata {
    store: JsonStore<Document>,
    recovery: Option<(PathBuf, Document)>,
    recovery_location: PathBuf,
    warning: Option<String>,
}

pub fn load() -> Result<Metadata, String> {
    Metadata::open(&settings_file()?)
}

pub fn settings_file() -> Result<PathBuf, String> {
    let dir = AppDirs::discover()
        .config
        .ok_or("The cloud settings folder is unavailable. Saved connections were not replaced.")?;
    Ok(dir.join(FILE))
}

/// The way out when the cloud settings can't be read and there's no recovery copy: the unreadable
/// file (and any recovery file) is archived beside it, never overwritten, and an empty list is
/// saved. rclone's own settings are untouched. Returns the folder that holds the copies.
pub fn start_over(path: &Path) -> Result<PathBuf, String> {
    let empty = Document {
        version: VERSION,
        conns: Vec::new(),
        change: None,
    };
    let fail = |error: io::Error| {
        format!(
            "Couldn't start over: {error} Existing files were kept. Choose Show settings folder, move {FILE} somewhere else, then choose Retry."
        )
    };
    let (mut store, snapshot) =
        JsonStore::review_unloaded(path, MAX_BYTES, empty.clone()).map_err(fail)?;
    let files = store.resolve_snapshot(snapshot, empty).map_err(fail)?;
    Ok(files.live.parent().unwrap_or(&files.live).to_path_buf())
}

impl Metadata {
    pub fn open(path: &Path) -> Result<Self, String> {
        let primary = JsonStore::open(
            path,
            MAX_BYTES,
            Document {
                version: VERSION,
                conns: Vec::new(),
                change: None,
            },
        )
        .and_then(|store| {
            validate(store.value()).map_err(io::Error::other)?;
            Ok(store)
        });
        let (store, mut warning) = match primary {
            Ok(store) => (store, None),
            Err(error) => {
                let store = JsonStore::open_recovery(path, MAX_BYTES).map_err(|recovery| {
                    format!(
                        "Couldn't read {FILE}: {error}. Recovery could not be loaded: {recovery}. Existing files were kept."
                    )
                })?;
                validate(store.value())?;
                (
                    store,
                    Some(format!(
                        "The primary cloud settings could not be read: {error}. A valid recovery is shown, but nothing was repaired or connected. Review both retained files."
                    )),
                )
            }
        };
        let recovery_location = store.recovery_path().map_err(|error| error.to_string())?;
        let recovery = match store.recovery() {
            Ok(Some(recovery)) => {
                if let Err(error) = validate(&recovery.pending) {
                    warning = Some(format!(
                        "The cloud recovery copy cannot be adopted: {error}. The primary remains loaded; automatic connections are paused and both files were kept."
                    ));
                    None
                } else {
                    Some((recovery_location.clone(), recovery.pending))
                }
            }
            Ok(None) => None,
            Err(error) => {
                warning = Some(format!(
                    "The cloud recovery copy cannot be read: {error}. Automatic connections are paused and both files were kept."
                ));
                None
            }
        };
        Ok(Self {
            store,
            recovery,
            recovery_location,
            warning,
        })
    }

    pub fn connections(&self) -> &[Conn] {
        &self
            .recovery
            .as_ref()
            .map_or_else(|| self.store.value(), |(_, document)| document)
            .conns
    }

    pub fn save(&mut self, conns: &[Conn]) -> io::Result<()> {
        self.ready().map_err(io::Error::other)?;
        let document = Document {
            version: self.store.value().version.max(VERSION),
            conns: conns.to_vec(),
            change: self.store.value().change.clone(),
        };
        self.persist(document)
    }

    pub fn is_dirty(&self) -> bool {
        self.store.is_dirty()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.store.revision()
    }

    pub fn ready(&self) -> Result<(), String> {
        self.recovery_ready()?;
        if self.pending_change().is_some() {
            return Err("A cloud configuration request requires reconciliation. Automatic connections and new configuration changes are paused; the saved intent and any known receipt were kept.".into());
        }
        Ok(())
    }

    fn recovery_ready(&self) -> Result<(), String> {
        if self.warning.is_some()
            || self.recovery.is_some()
            || self
                .store
                .recovery()
                .map_err(|error| {
                    format!(
                        "Couldn't inspect cloud recovery: {error} Automatic connections are paused."
                    )
                })?
                .is_some()
        {
            return Err("A cloud recovery snapshot is pending. Automatic connections and configuration changes are paused; both snapshots were kept.".into());
        }
        Ok(())
    }

    pub fn pending_change(&self) -> Option<&ChangeRecord> {
        self.recovery
            .as_ref()
            .map_or_else(|| self.store.value(), |(_, document)| document)
            .change
            .as_ref()
            .filter(|record| !record.settled)
    }

    pub fn begin_change(&mut self, change: Change, conns: &[Conn]) -> io::Result<()> {
        self.ready().map_err(io::Error::other)?;
        if conns != self.store.value().conns {
            return Err(io::Error::other(
                "Save the current cloud metadata before accepting a configuration change.",
            ));
        }
        let document = Document {
            version: self.store.value().version.max(RECONCILIATION_VERSION),
            conns: conns.to_vec(),
            change: Some(ChangeRecord {
                request_id: Some(
                    lucis_rover_platform::random::bytes::<16>()?
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect(),
                ),
                change,
                receipt: None,
                settled: false,
                resolution: None,
            }),
        };
        self.persist(document)
    }

    pub fn record_receipt(&mut self, receipt: Receipt) -> io::Result<()> {
        let mut document = self.store.value().clone();
        let record = document
            .change
            .as_mut()
            .filter(|record| !record.settled)
            .ok_or_else(|| io::Error::other("There is no pending cloud configuration intent."))?;
        if record
            .receipt
            .is_some_and(|known| known != Receipt::Unconfirmed && known != receipt)
        {
            return Err(io::Error::other(
                "A known cloud configuration receipt cannot be replaced by a different outcome.",
            ));
        }
        record.receipt = Some(receipt);
        self.persist(document)
    }

    pub fn finish_change(&mut self, offline: bool) -> io::Result<()> {
        self.recovery_ready().map_err(io::Error::other)?;
        let mut document = self.store.value().clone();
        let record = document
            .change
            .as_mut()
            .filter(|record| !record.settled)
            .ok_or_else(|| io::Error::other("There is no pending cloud configuration intent."))?;
        match record.receipt {
            Some(Receipt::Saved) => {
                let connection = record.change.connection().clone();
                match document
                    .conns
                    .iter_mut()
                    .find(|conn| conn.id == connection.id)
                {
                    Some(existing) => *existing = connection,
                    None => document.conns.push(connection),
                }
            }
            Some(Receipt::Deleted) => {
                document
                    .conns
                    .retain(|conn| conn.id != record.change.connection().id);
            }
            Some(Receipt::Unchanged) => {}
            None | Some(Receipt::Unconfirmed) => {
                return Err(io::Error::other(
                    "Cloud configuration is unconfirmed. Recheck it explicitly before resolving metadata.",
                ));
            }
        }
        record.settled = true;
        if offline {
            for connection in &mut document.conns {
                connection.automount = false;
            }
        }
        self.persist(document)
    }

    pub fn retry_change_persistence(&mut self) -> io::Result<()> {
        self.recovery_ready().map_err(io::Error::other)?;
        self.store.save()
    }

    fn persist(&mut self, document: Document) -> io::Result<()> {
        validate(&document).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        *self.store.edit()? = document;
        self.store.save()
    }

    pub fn recovery_path(&self) -> Option<&Path> {
        (self.recovery.is_some() || self.warning.is_some())
            .then_some(self.recovery_location.as_path())
    }

    pub fn recovery_warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn recover(&mut self, conns: &[Conn]) -> io::Result<PathBuf> {
        let document = Document {
            version: self.store.value().version.max(VERSION),
            conns: conns.to_vec(),
            change: self.store.value().change.clone(),
        };
        validate(&document).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        *self.store.edit()? = document.clone();
        let path = self.store.export_recovery()?;
        self.recovery = Some((path.clone(), document));
        Ok(path)
    }
}

fn validate(document: &Document) -> Result<(), String> {
    if document.version > RECONCILIATION_VERSION {
        return Err(format!(
            "{FILE} uses unsupported version {}. The existing file was kept; use a compatible Lucis Rover version.",
            document.version
        ));
    }
    if let Some(record) = &document.change {
        if document.version < CHANGE_VERSION {
            return Err(
                "cloud.json configuration intents require version 2. The existing file was kept."
                    .into(),
            );
        }
        if (record.resolution.is_some() || record.request_id.is_some())
            && document.version < RECONCILIATION_VERSION
        {
            return Err(
                "cloud.json request identities and shortcut unlink resolutions require version 3. The existing file was kept."
                    .into(),
            );
        }
        validate_connections(std::slice::from_ref(record.change.connection()))?;
        if let Some(previous) = record.change.previous() {
            validate_connections(std::slice::from_ref(previous))?;
        }
        record.validate(&document.conns)?;
    }
    validate_connections(&document.conns)
}

fn validate_connections(conns: &[Conn]) -> Result<(), String> {
    // Match rclone's config-name grammar, not connection strings with inline overrides.
    let name = Regex::new(r"\A[\p{L}\p{N}_.+@]+(?:[ -]+[\p{L}\p{N}_.+@-]+)*\z")
        .map_err(|error| format!("Couldn't validate cloud connection names: {error}"))?;
    let mut ids = HashSet::new();
    for conn in conns {
        if conn.values.keys().any(|key| {
            !conn
                .kind
                .fields()
                .iter()
                .any(|field| field.key == key && field.kind != super::FieldKind::Secret)
        }) {
            return Err(format!(
                "{FILE} contains secret or unsupported connection fields. The existing file was kept; secrets belong only in the encrypted backend configuration."
            ));
        }
        if !name.is_match(&conn.id)
            || conn.id.len() == 1 && conn.id.as_bytes()[0].is_ascii_alphabetic()
        {
            return Err(format!(
                "{FILE} contains an invalid remote ID. Connection strings and drive letters are not remote IDs. The existing file was kept."
            ));
        }
        if !ids.insert(&conn.id) {
            return Err(format!(
                "{FILE} contains duplicate remote IDs. The existing file was kept; no connection was selected or removed."
            ));
        }
        if conn.name.trim().is_empty()
            || conn
                .letter
                .is_some_and(|letter| !letter.is_ascii_alphabetic())
            || conn
                .folder
                .as_ref()
                .is_some_and(|folder| !folder.is_absolute())
        {
            return Err(format!(
                "{FILE} contains an invalid connection name, drive letter or folder. The existing file was kept."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
fn load_at(path: &Path) -> Result<Vec<Conn>, String> {
    Metadata::open(path).map(|metadata| metadata.connections().to_vec())
}

#[cfg(test)]
fn save_to(dirs: &AppDirs, conns: &[Conn]) -> io::Result<()> {
    let dir = dirs.config.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "The cloud settings folder is unavailable.",
        )
    })?;
    Metadata::open(&dir.join(FILE))
        .map_err(io::Error::other)?
        .save(conns)
}

#[cfg(test)]
mod tests;
