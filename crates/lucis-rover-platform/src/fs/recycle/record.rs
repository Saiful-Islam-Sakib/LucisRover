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

/// What a `$I` record says about one recycled item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub original: PathBuf,
    /// Deletion time as a FILETIME.
    pub deleted: i64,
    /// Size recorded at deletion (a folder's is its contents').
    pub size: u64,
}

/// Parses a Recycle Bin `$I` file: (original path, deletion FILETIME).
pub fn read_info_file(path: &Path) -> io::Result<(PathBuf, i64)> {
    read_record(path).map(|r| (r.original, r.deleted))
}

/// Reads and parses a Recycle Bin `$I` file.
pub fn read_record(path: &Path) -> io::Result<Record> {
    const LIMIT: u64 = 128 << 10;
    let data = osfs::read_bounded(osfs::open_snapshot(path)?, LIMIT)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("the Recycle Bin record is too large"));
    }
    parse_record(&data).ok_or_else(|| io::Error::other("invalid Recycle Bin record"))
}

pub fn parse_info_file(data: &[u8]) -> Option<(PathBuf, i64)> {
    parse_record(data).map(|r| (r.original, r.deleted))
}

pub fn parse_record(data: &[u8]) -> Option<Record> {
    let le64 = |i: usize| Some(i64::from_le_bytes(data.get(i..i + 8)?.try_into().ok()?));
    let version = le64(0)?;
    let size = le64(8)? as u64;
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
    original.is_absolute().then_some(Record {
        original,
        deleted,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn records_round_trip_path_size_and_time() {
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let path = Path::new(r"C:\Users\someone\Report final.docx");
        let record = parse_record(&info_file_bytes(path, 12_345, when)).unwrap();
        assert_eq!(record.original, path);
        assert_eq!(record.size, 12_345);
        assert_eq!(
            record.deleted,
            (1_700_000_000 + 11_644_473_600) * 10_000_000
        );
        assert_eq!(
            parse_info_file(&info_file_bytes(path, 1, when)),
            Some((path.to_path_buf(), record.deleted))
        );
        assert!(parse_record(b"short").is_none());
    }
}
