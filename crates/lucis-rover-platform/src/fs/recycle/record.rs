//! Native Windows `$I` record encoding and bounded snapshot reads.

#![forbid(unsafe_code)]

use crate::fs::osfs;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// A version 2 `$I` record: header, size, deletion time, then the original path.
pub fn info_file_bytes(original: &Path, size: u64, when: SystemTime) -> Vec<u8> {
    // FILETIME: 100 ns ticks since 1601-01-01.
    const EPOCH_GAP: u64 = 11_644_473_600;
    let since = when
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let filetime =
        (since.as_secs() + EPOCH_GAP) * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    let name = crate::wstr::wide(original);
    let mut out = Vec::with_capacity(28 + name.len() * 2);
    out.extend(2i64.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(filetime.to_le_bytes());
    out.extend((name.len() as u32).to_le_bytes());
    for c in name {
        out.extend(c.to_le_bytes());
    }
    out
}

/// Parses a Recycle Bin `$I` file: (original path, deletion FILETIME).
pub fn read_info_file(path: &Path) -> io::Result<(PathBuf, i64)> {
    const LIMIT: u64 = 128 << 10;
    let data = osfs::read_bounded(osfs::open_snapshot(path)?, LIMIT)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("the Recycle Bin record is too large"));
    }
    parse_info_file(&data).ok_or_else(|| io::Error::other("invalid Recycle Bin record"))
}

pub fn parse_info_file(data: &[u8]) -> Option<(PathBuf, i64)> {
    let le64 = |i: usize| Some(i64::from_le_bytes(data.get(i..i + 8)?.try_into().ok()?));
    let version = le64(0)?;
    let deleted = le64(16)?;
    let name_bytes = match version {
        1 => data.get(24..)?,
        2 => {
            let chars = u32::from_le_bytes(data.get(24..28)?.try_into().ok()?) as usize;
            data.get(28..28 + chars * 2)?
        }
        _ => return None,
    };
    let units: Vec<u16> = name_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = units.iter().position(|&unit| unit == 0)?;
    if end == 0 {
        return None;
    }
    let original = PathBuf::from(OsString::from_wide(&units[..end]));
    original.is_absolute().then_some((original, deleted))
}
