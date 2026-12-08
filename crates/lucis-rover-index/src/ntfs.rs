//! Fast NTFS enumeration: asks the file system for every record in its Master File Table with
//! `FSCTL_ENUM_USN_DATA` — names and parent links for millions of files in seconds. Opening the
//! volume needs administrator rights, so the app runs this in its elevated helper and receives
//! the records over a pipe in the small binary format below.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
};

use crate::store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, FsEntry, Index, UNKNOWN_SIZE};

#[derive(Clone, Debug, PartialEq)]
pub struct MftRecord {
    /// File reference number (MFT index + sequence).
    pub frn: u64,
    pub parent: u64,
    pub attrs: u32,
    pub name: String,
}

/// The MFT index of a volume's root folder.
const ROOT_INDEX: u64 = 5;
const END: u64 = u64::MAX;
const FAILED: u64 = u64::MAX - 1;

/// Calls `sink` for every file and folder on NTFS volume `drive` (e.g. `'C'`); stops early when
/// `sink` returns false.
pub fn enumerate(drive: char, mut sink: impl FnMut(MftRecord) -> bool) -> Result<(), String> {
    use std::{ffi::c_void, mem::size_of};
    use windows::{
        Win32::{
            Foundation::{CloseHandle, ERROR_HANDLE_EOF},
            Storage::FileSystem::{
                CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
                OPEN_EXISTING,
            },
            System::{
                IO::DeviceIoControl,
                Ioctl::{
                    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, MFT_ENUM_DATA_V0,
                    USN_JOURNAL_DATA_V0,
                },
            },
        },
        core::PCWSTR,
    };

    if !drive.is_ascii_alphabetic() {
        return Err(format!("Invalid drive letter: {drive}"));
    }
    let path: Vec<u16> = format!(r"\\.\{drive}:")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0x8000_0000,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't open drive {drive}: {e}"))?;
    struct Guard(windows::Win32::Foundation::HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let handle = Guard(handle);

    let mut journal = USN_JOURNAL_DATA_V0::default();
    let mut returned = 0u32;
    let high = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some((&mut journal as *mut USN_JOURNAL_DATA_V0).cast::<c_void>()),
            size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map(|_| journal.NextUsn)
    .unwrap_or(i64::MAX);

    let mut med = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: high,
    };
    // u64 storage keeps the records 8-byte aligned.
    let mut buf = vec![0u64; 1 << 17];
    let bytes_len = buf.len() * 8;
    loop {
        let r = unsafe {
            DeviceIoControl(
                handle.0,
                FSCTL_ENUM_USN_DATA,
                Some((&med as *const MFT_ENUM_DATA_V0).cast::<c_void>()),
                size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr().cast()),
                bytes_len as u32,
                Some(&mut returned),
                None,
            )
        };
        if let Err(e) = r {
            if e.code() == ERROR_HANDLE_EOF.to_hresult() {
                return Ok(());
            }
            return Err(format!("Couldn't read the file table of {drive}: {e}"));
        }
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), returned as usize) };
        if bytes.len() <= 8 {
            return Ok(());
        }
        let (next, records) = parse_buffer(bytes);
        for rec in records {
            if !sink(rec) {
                return Ok(());
            }
        }
        med.StartFileReferenceNumber = next;
    }
}

/// Splits one `FSCTL_ENUM_USN_DATA` output buffer into the next start FRN and its records
/// (`USN_RECORD_V2`; other versions are skipped).
pub(crate) fn parse_buffer(bytes: &[u8]) -> (u64, Vec<MftRecord>) {
    let u16_at = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
    let u32_at = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_le_bytes(bytes[o..o + 8].try_into().unwrap());
    let next = u64_at(0);
    let mut out = Vec::new();
    let mut off = 8;
    while off + 60 <= bytes.len() {
        let len = u32_at(off) as usize;
        if len < 60 || off + len > bytes.len() {
            break;
        }
        if u16_at(off + 4) == 2 {
            let name_len = u16_at(off + 56) as usize;
            let name_off = u16_at(off + 58) as usize;
            if name_off + name_len <= len {
                let units: Vec<u16> = bytes[off + name_off..off + name_off + name_len]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                out.push(MftRecord {
                    frn: u64_at(off + 8),
                    parent: u64_at(off + 16),
                    attrs: u32_at(off + 52),
                    name: String::from_utf16_lossy(&units),
                });
            }
        }
        off += len;
    }
    (next, out)
}

fn flags_of(attrs: u32) -> u16 {
    let mut f = 0;
    if attrs & 0x10 != 0 {
        f |= F_DIR;
    }
    if attrs & 0x2 != 0 {
        f |= F_HIDDEN;
    }
    if attrs & 0x4 != 0 {
        f |= F_SYSTEM;
    }
    if attrs & 0x400 != 0 {
        f |= F_REPARSE;
    }
    f
}

/// Adds drive `root_name` (e.g. `C:`) to `index` from its MFT records. Sizes and dates are left
/// unknown; a folder walk fills them in later.
pub fn add_volume(index: &mut Index, root_name: &str, records: Vec<MftRecord>) {
    let root = index.add_root(root_name);
    let mut ids: HashMap<u64, u32> = HashMap::with_capacity(records.len());
    let mut links = Vec::with_capacity(records.len());
    for r in records {
        let flags = flags_of(r.attrs);
        let id = index.add_unlinked(&FsEntry {
            name: r.name,
            flags,
            size: UNKNOWN_SIZE,
            mtime: 0,
            ctime: 0,
        });
        ids.insert(r.frn, id);
        links.push((id, r.parent));
    }
    for (id, parent) in links {
        if let Some(&p) = ids.get(&parent) {
            if p != id {
                index.link(id, p);
            }
        } else if parent & 0x0000_FFFF_FFFF_FFFF == ROOT_INDEX {
            index.link(id, root);
        }
    }
}

// ---- pipe format ------------------------------------------------------------------------------

pub fn write_record(w: &mut impl Write, r: &MftRecord) -> io::Result<()> {
    let units: Vec<u16> = r.name.encode_utf16().collect();
    w.write_all(&r.frn.to_le_bytes())?;
    w.write_all(&r.parent.to_le_bytes())?;
    w.write_all(&r.attrs.to_le_bytes())?;
    w.write_all(&(units.len() as u16).to_le_bytes())?;
    for u in units {
        w.write_all(&u.to_le_bytes())?;
    }
    Ok(())
}

pub fn write_end(w: &mut impl Write, error: Option<&str>) -> io::Result<()> {
    match error {
        None => w.write_all(&END.to_le_bytes()),
        Some(e) => {
            let e = &e.as_bytes()[..e.len().min(4000)];
            w.write_all(&FAILED.to_le_bytes())?;
            w.write_all(&(e.len() as u16).to_le_bytes())?;
            w.write_all(e)
        }
    }
}

/// Reads records written by [`write_record`] until the end marker.
pub fn read_records(r: &mut impl Read) -> Result<Vec<MftRecord>, String> {
    read_records_with_budget(r, &mut (512 * 1024 * 1024))
}

/// Shares a conservative retained-record/name allocation budget across volume streams.
pub fn read_records_with_budget(
    r: &mut impl Read,
    budget: &mut usize,
) -> Result<Vec<MftRecord>, String> {
    let io = |e: io::Error| format!("The index helper stopped unexpectedly: {e}");
    let mut out = Vec::new();
    let mut b8 = [0; 8];
    let mut b4 = [0; 4];
    let mut b2 = [0; 2];
    loop {
        r.read_exact(&mut b8).map_err(io)?;
        let frn = u64::from_le_bytes(b8);
        if frn == END {
            return Ok(out);
        }
        if frn == FAILED {
            r.read_exact(&mut b2).map_err(io)?;
            let mut msg = vec![0; u16::from_le_bytes(b2) as usize];
            r.read_exact(&mut msg).map_err(io)?;
            return Err(String::from_utf8_lossy(&msg).into_owned());
        }
        r.read_exact(&mut b8).map_err(io)?;
        let parent = u64::from_le_bytes(b8);
        r.read_exact(&mut b4).map_err(io)?;
        let attrs = u32::from_le_bytes(b4);
        r.read_exact(&mut b2).map_err(io)?;
        let length = u16::from_le_bytes(b2) as usize;
        // Account for vector growth and worst-case UTF-8 string capacity before allocating.
        let charge =
            std::mem::size_of::<MftRecord>() * (if out.is_empty() { 6 } else { 2 }) + length * 6;
        *budget = budget.checked_sub(charge).ok_or_else(|| {
            "The index helper exceeded its record-memory budget; use ordinary indexing.".to_owned()
        })?;
        let mut units = vec![0u8; length * 2];
        r.read_exact(&mut units).map_err(io)?;
        let units: Vec<u16> = units
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        out.push(MftRecord {
            frn,
            parent,
            attrs,
            name: String::from_utf16_lossy(&units),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_memory_budget_is_shared_across_completed_volumes() {
        let record = MftRecord {
            frn: 7,
            parent: 5,
            attrs: 0,
            name: "x".repeat(60),
        };
        let mut wire = vec![];
        write_record(&mut wire, &record).unwrap();
        write_end(&mut wire, None).unwrap();
        let mut budget = 800;
        assert_eq!(
            read_records_with_budget(&mut wire.as_slice(), &mut budget).unwrap(),
            vec![record]
        );
        assert!(
            read_records_with_budget(&mut wire.as_slice(), &mut budget)
                .unwrap_err()
                .contains("memory budget")
        );
        let mut truncated = &wire[..20];
        assert!(
            read_records_with_budget(&mut truncated, &mut 800)
                .unwrap_err()
                .contains("stopped unexpectedly")
        );
    }

    fn usn_v2(frn: u64, parent: u64, attrs: u32, name: &str) -> Vec<u8> {
        let units: Vec<u8> = name.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let len = (60 + units.len()).div_ceil(8) * 8;
        let mut b = vec![0; len];
        b[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        b[4..6].copy_from_slice(&2u16.to_le_bytes());
        b[8..16].copy_from_slice(&frn.to_le_bytes());
        b[16..24].copy_from_slice(&parent.to_le_bytes());
        b[52..56].copy_from_slice(&attrs.to_le_bytes());
        b[56..58].copy_from_slice(&(units.len() as u16).to_le_bytes());
        b[58..60].copy_from_slice(&60u16.to_le_bytes());
        b[60..60 + units.len()].copy_from_slice(&units);
        b
    }

    #[test]
    fn parses_buffers_and_builds_paths() {
        let root = (1u64 << 48) | ROOT_INDEX;
        let users = (3u64 << 48) | 40;
        let mut buf = 99u64.to_le_bytes().to_vec();
        buf.extend(usn_v2(users + 1, users, 0x20, "ntuser.dat"));
        buf.extend(usn_v2(users, root, 0x10, "Users"));
        let (next, recs) = parse_buffer(&buf);
        assert_eq!(next, 99);
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[1].name, "Users");

        let mut wire = Vec::new();
        for r in &recs {
            write_record(&mut wire, r).unwrap();
        }
        write_end(&mut wire, None).unwrap();
        let back = read_records(&mut wire.as_slice()).unwrap();
        assert_eq!(back, recs);

        let mut ix = Index::new();
        add_volume(&mut ix, "C:", back);
        let id = ix.lookup(r"C:\Users\ntuser.dat").unwrap();
        assert_eq!(ix.path(id), r"C:\Users\ntuser.dat");

        let mut wire = Vec::new();
        write_end(&mut wire, Some("Access denied")).unwrap();
        assert_eq!(
            read_records(&mut wire.as_slice()),
            Err("Access denied".into())
        );
    }
}
