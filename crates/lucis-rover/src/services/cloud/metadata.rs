use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Conn, FILE};
use crate::{platform::dirs::AppDirs, services::stores::json::JsonStore};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    version: u32,
    conns: Vec<Conn>,
}

pub struct Metadata {
    store: JsonStore<Document>,
    recovery: Option<(PathBuf, Document)>,
}

pub fn load() -> Result<Metadata, String> {
    let dir = AppDirs::discover()
        .config
        .ok_or("The cloud settings folder is unavailable. Saved connections were not replaced.")?;
    Metadata::open(&dir.join(FILE))
}

impl Metadata {
    pub fn open(path: &Path) -> Result<Self, String> {
        let store = JsonStore::open(
            path,
            MAX_BYTES,
            Document {
                version: VERSION,
                conns: Vec::new(),
            },
        )
        .map_err(|error| format!("Couldn't read {FILE}: {error} The existing file was kept."))?;
        validate(store.value())?;
        let recovery = match store.recovery().map_err(|error| {
            format!("Couldn't read the cloud recovery snapshot: {error} Both files were kept.")
        })? {
            Some(recovery) => {
                validate(&recovery.pending)?;
                Some((
                    store.recovery_path().map_err(|error| error.to_string())?,
                    recovery.pending,
                ))
            }
            None => None,
        };
        Ok(Self { store, recovery })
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
            version: VERSION,
            conns: conns.to_vec(),
        };
        validate(&document).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        *self.store.edit()? = document;
        self.store.save()
    }

    pub fn is_dirty(&self) -> bool {
        self.store.is_dirty()
    }

    pub fn ready(&self) -> Result<(), String> {
        if self.recovery.is_some()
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

    pub fn recovery_path(&self) -> Option<&Path> {
        self.recovery.as_ref().map(|(path, _)| path.as_path())
    }

    pub fn recover(&mut self, conns: &[Conn]) -> io::Result<PathBuf> {
        let document = Document {
            version: VERSION,
            conns: conns.to_vec(),
        };
        validate(&document).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        *self.store.edit()? = document.clone();
        let path = self.store.export_recovery()?;
        self.recovery = Some((path.clone(), document));
        Ok(path)
    }
}

fn validate(document: &Document) -> Result<(), String> {
    if document.version > VERSION {
        return Err(format!(
            "{FILE} uses unsupported version {}. The existing file was kept; use a compatible Lucis Rover version.",
            document.version
        ));
    }
    // Match rclone's config-name grammar, not connection strings with inline overrides.
    let name = Regex::new(r"\A[\p{L}\p{N}_.+@]+(?:[ -]+[\p{L}\p{N}_.+@-]+)*\z")
        .map_err(|error| format!("Couldn't validate cloud connection names: {error}"))?;
    let mut ids = HashSet::new();
    for conn in &document.conns {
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
        {
            return Err(format!(
                "{FILE} contains an invalid connection name or drive letter. The existing file was kept."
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
