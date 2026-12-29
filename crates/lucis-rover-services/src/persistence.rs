use std::{fs::File, io, path::Path};

use lucis_rover_platform::fs::{open_snapshot, read_bounded};
use serde::de::DeserializeOwned;

mod store;
pub use store::{
    ItemKeys, JsonStore, Recovery, RecoverySnapshot, ResolutionFiles, lock_directory_writes,
    merge_values,
};
pub mod snapshots;

fn read_bytes(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match open_snapshot(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    read_file(file, limit).map(Some)
}

fn read_file(file: File, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The configuration is not a regular file.",
        ));
    }
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("The configuration exceeds its {limit}-byte read limit."),
        )
    };
    if metadata.len() > limit {
        return Err(too_large());
    }
    let bytes = read_bounded(file, limit)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    serde_json::from_slice(bytes).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Invalid JSON at line {}, column {} ({:?}).",
                error.line(),
                error.column(),
                error.classify()
            ),
        )
    })
}
