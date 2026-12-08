use std::{collections::HashSet, io, path::Path};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Conn, FILE};
use crate::{platform::dirs::AppDirs, services::stores::json::JsonStore};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    version: u32,
    conns: Vec<Conn>,
}

pub struct Metadata {
    store: JsonStore<Document>,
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
        Ok(Self { store })
    }

    pub fn connections(&self) -> &[Conn] {
        &self.store.value().conns
    }

    pub fn save(&mut self, conns: &[Conn]) -> io::Result<()> {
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
