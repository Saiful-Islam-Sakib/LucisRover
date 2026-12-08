use std::{collections::HashSet, io, path::Path};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Conn, FILE};
use crate::{platform::dirs::AppDirs, services::stores::json};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Document {
    #[serde(default)]
    version: u32,
    conns: Vec<Conn>,
}

pub fn load() -> Result<Vec<Conn>, String> {
    let dir = AppDirs::discover()
        .config
        .ok_or("The cloud settings folder is unavailable. Saved connections were not replaced.")?;
    load_at(&dir.join(FILE))
}

fn load_at(path: &Path) -> Result<Vec<Conn>, String> {
    let Some(document) = json::read::<Document>(path, MAX_BYTES)
        .map_err(|error| format!("Couldn't read {FILE}: {error} The existing file was kept."))?
    else {
        return Ok(Vec::new());
    };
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
    Ok(document.conns)
}

pub fn save(conns: &[Conn]) -> io::Result<()> {
    save_to(&AppDirs::discover(), conns)
}

fn save_to(dirs: &AppDirs, conns: &[Conn]) -> io::Result<()> {
    if dirs.config.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The cloud settings folder is unavailable.",
        ));
    }
    let document = Document {
        version: VERSION,
        conns: conns.to_vec(),
    };
    let text = serde_json::to_string_pretty(&document).map_err(io::Error::other)?;
    dirs.write_config(FILE, &text)
}

#[cfg(test)]
mod tests;
