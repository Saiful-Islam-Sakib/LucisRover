use std::{io, path::Path};

use lucis_rover_ops::osfs;
use serde::de::DeserializeOwned;

pub(crate) fn read<T: DeserializeOwned>(path: &Path, limit: u64) -> io::Result<Option<T>> {
    let file = match osfs::open_snapshot(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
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
    let bytes = osfs::read_bounded(file, limit)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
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
