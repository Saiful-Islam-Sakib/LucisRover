//! Checked native strings and known normalization-sensitive names for shell parsing.

use crate::wstr;
use std::{
    io,
    path::{Component, Path},
};

pub fn parsing_path(path: &Path) -> io::Result<Vec<u16>> {
    let path = lucis_rover_core::path::plain_path(path.to_path_buf());
    let wide = wstr::wide_checked(&path)?;
    if path.components().any(|component| {
        matches!(component, Component::Normal(name)
            if lucis_rover_core::path::is_special_name(&name.to_string_lossy()))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The Windows shell can't safely address literal device, trailing-dot or trailing-space names. Use Lucis Rover's built-in file operations instead.",
        ));
    }
    Ok(wide)
}
