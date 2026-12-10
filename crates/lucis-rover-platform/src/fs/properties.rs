//! Native file facts and attribute adapters; callers own discovery and edit lifetimes.

use super::{
    FileReference,
    windows::{identity, mark_removed, open},
};
use crate::{error::io_error, wstr::wide_path as wide};
use std::{
    fs::File,
    io,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SID_NAME_USE,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL,
            FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
            FileStandardInfo, FindClose, FindFirstFileW, FindFirstStreamW, FindNextStreamW,
            FindStreamInfoStandard, GetCompressedFileSizeW, GetDiskFreeSpaceW,
            GetFileInformationByHandle, GetFileInformationByHandleEx, OPEN_EXISTING,
            SetFileInformationByHandle, WIN32_FIND_DATAW, WIN32_FIND_STREAM_DATA,
        },
    },
    core::{PCWSTR, PWSTR},
};

pub const READONLY: u32 = 0x1;
pub const HIDDEN: u32 = 0x2;
pub const SYSTEM: u32 = 0x4;
pub const ARCHIVE: u32 = 0x20;
pub const SPARSE: u32 = 0x200;
pub const REPARSE: u32 = 0x400;
pub const COMPRESSED: u32 = 0x800;
pub const OFFLINE: u32 = 0x1000;
pub const NOT_INDEXED: u32 = 0x2000;
pub const ENCRYPTED: u32 = 0x4000;
pub const INTEGRITY: u32 = 0x8000;
pub const RECALL_ON_OPEN: u32 = 0x4_0000;
pub const PINNED: u32 = 0x8_0000;
pub const UNPINNED: u32 = 0x10_0000;
pub const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

#[derive(Default)]
pub struct FileFacts {
    pub links: Option<u32>,
    pub on_disk: Option<u64>,
    pub file_id: Option<String>,
}

pub fn file_facts(path: &Path, is_dir: bool) -> FileFacts {
    let mut it = FileFacts::default();
    let w = wide(path);
    // SAFETY: The terminated path and correctly sized output structs remain live.
    // A successful no-follow handle is closed after the synchronous queries.
    unsafe {
        if let Ok(h) = CreateFileW(
            PCWSTR(w.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        ) {
            it = file_facts_handle(h, is_dir);
            let _ = CloseHandle(h);
        }
    }
    it
}

pub fn file_facts_reference(target: &FileReference, is_dir: bool) -> FileFacts {
    file_facts_handle(HANDLE(target.file.as_raw_handle()), is_dir)
}

fn file_facts_handle(handle: HANDLE, is_dir: bool) -> FileFacts {
    let mut it = FileFacts::default();
    let mut std_info = FILE_STANDARD_INFO::default();
    // SAFETY: Callers retain the borrowed file handle through both synchronous queries.
    // Each initialized writable native output has its documented layout and size.
    unsafe {
        if GetFileInformationByHandleEx(
            handle,
            FileStandardInfo,
            (&raw mut std_info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
        .is_ok()
        {
            it.links = Some(std_info.NumberOfLinks);
            if !is_dir {
                it.on_disk = Some(std_info.AllocationSize.max(0) as u64);
            }
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if GetFileInformationByHandle(handle, &mut info).is_ok() {
            let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
            it.file_id = Some(format!(
                "{id:#018x} on volume {:08X}",
                info.dwVolumeSerialNumber
            ));
        }
    }
    it
}

pub fn reparse_tag(path: &Path) -> u32 {
    let mut data = WIN32_FIND_DATAW::default();
    let w = wide(path);
    // SAFETY: The terminated input and writable native find-data buffer remain live.
    unsafe { FindFirstFileW(PCWSTR(w.as_ptr()), &mut data) }
        .map(|h| {
            // SAFETY: This scope owns the successful find handle and closes it once.
            unsafe {
                let _ = FindClose(h);
            }
            data.dwReserved0
        })
        .unwrap_or(0)
}

/// Alternate data streams (not the file's main contents).
pub fn streams(path: &Path) -> Vec<(String, u64)> {
    let w = wide(path);
    let mut out = Vec::new();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: The terminated path and correctly sized writable stream-data buffer remain live.
    let Ok(h) = (unsafe {
        FindFirstStreamW(
            PCWSTR(w.as_ptr()),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            None,
        )
    }) else {
        return out;
    };
    loop {
        let name = String::from_utf16_lossy(
            &data.cStreamName[..data
                .cStreamName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cStreamName.len())],
        );
        // ":Zone.Identifier:$DATA" -> "Zone.Identifier"; "::$DATA" is the main stream.
        let name = name.trim_end_matches(":$DATA").trim_start_matches(':');
        if !name.is_empty() {
            out.push((name.to_owned(), data.StreamSize.max(0) as u64));
        }
        // SAFETY: This scope retains the find handle and the writable stream-data buffer.
        if unsafe { FindNextStreamW(h, (&raw mut data).cast()) }.is_err() {
            break;
        }
    }
    // SAFETY: This scope owns the successful find handle and closes it once.
    unsafe {
        let _ = FindClose(h);
    }
    out
}

pub fn owner(path: &Path) -> Option<String> {
    let w = wide(path);
    let mut sid = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: The terminated path and writable pointer slots remain live. A successful
    // descriptor owns the borrowed SID through LookupAccountSidW and is freed below.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            &mut sd,
        )
    };
    if r.0 != 0 {
        return None;
    }
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let (mut n, mut d) = (name.len() as u32, domain.len() as u32);
    let mut use_ = SID_NAME_USE::default();
    // SAFETY: The descriptor retains the SID; both output slices have their supplied capacities.
    let ok = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut d,
            &mut use_,
        )
    }
    .is_ok();
    // SAFETY: GetNamedSecurityInfoW returned this single locally allocated descriptor.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    ok.then(|| {
        let name = String::from_utf16_lossy(&name[..n as usize]);
        let domain = String::from_utf16_lossy(&domain[..d as usize]);
        if domain.is_empty() {
            name
        } else {
            format!("{domain}\\{name}")
        }
    })
}

/// Bytes per cluster on the volume holding `path`.
pub fn cluster(path: &Path) -> u64 {
    let Some(root) = super::volume::volume_root(path) else {
        return 4096;
    };
    let w = crate::wstr::wide(&root);
    let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
    // SAFETY: The terminated root and four independently writable counters remain live.
    let ok = unsafe {
        GetDiskFreeSpaceW(
            PCWSTR(w.as_ptr()),
            Some(&mut spc),
            Some(&mut bps),
            Some(&mut free),
            Some(&mut total),
        )
    }
    .is_ok();
    if ok && spc > 0 && bps > 0 {
        u64::from(spc) * u64::from(bps)
    } else {
        4096
    }
}

/// Compressed/sparse sizes come from the filesystem; other sizes round to clusters.
pub fn on_disk(path: &Path, size: u64, attrs: u32, cluster: u64) -> u64 {
    let size = if attrs & (COMPRESSED | SPARSE) != 0 {
        let w = wide(path);
        let mut high = 0u32;
        // SAFETY: The terminated path and writable high-size counter remain live.
        let low = unsafe { GetCompressedFileSizeW(PCWSTR(w.as_ptr()), Some(&mut high)) };
        if low == u32::MAX {
            size
        } else {
            (u64::from(high) << 32) | u64::from(low)
        }
    } else if attrs & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0 {
        0
    } else {
        size
    };
    size.div_ceil(cluster) * cluster
}

/// Sets or clears read-only / hidden.
pub fn set_attr(path: &Path, flag: u32, on: bool) -> std::io::Result<()> {
    set_attr_guarded(&FileReference::open(path)?, path, flag, on)
}

fn open_guarded(target: &FileReference, path: &Path, access: u32) -> io::Result<File> {
    let file = open(
        path,
        access | FILE_READ_ATTRIBUTES.0,
        FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0),
    )?;
    if identity(&file)? != target.identity() {
        return Err(io::Error::other(
            "The Properties target was replaced. Refresh and inspect it before changing it; the replacement was not modified.",
        ));
    }
    Ok(file)
}

/// Changes only the reviewed object, not a replacement at its former pathname.
pub fn set_attr_guarded(
    target: &FileReference,
    path: &Path,
    flag: u32,
    on: bool,
) -> io::Result<()> {
    if !matches!(flag, READONLY | HIDDEN) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only Read-only and Hidden attributes can be changed here.",
        ));
    }
    let file = open_guarded(target, path, FILE_WRITE_ATTRIBUTES.0)?;
    set_attr_file(&file, flag, on)
}

fn set_attr_file(file: &File, flag: u32, on: bool) -> io::Result<()> {
    let attrs = file.metadata()?.file_attributes();
    let attrs = (if on { attrs | flag } else { attrs & !flag }) & !FILE_ATTRIBUTE_NORMAL.0;
    let info = FILE_BASIC_INFO {
        FileAttributes: if attrs == 0 {
            FILE_ATTRIBUTE_NORMAL.0
        } else {
            attrs
        },
        ..Default::default()
    };
    // SAFETY: The owned no-follow handle identifies the reviewed object and has write-attribute
    // access. The live buffer has its documented layout; zero times preserve existing timestamps.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (&raw const info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .map_err(io_error)
}

/// Removes the "came from the internet" mark (the `Zone.Identifier` stream).
pub fn unblock(path: &Path) -> std::io::Result<()> {
    unblock_guarded(&FileReference::open(path)?, path)
}

/// Deletes only the reviewed file's Zone stream, retaining its exact stream handle.
pub fn unblock_guarded(target: &FileReference, path: &Path) -> io::Result<()> {
    let prepared = super::os_path(path);
    let mut s = prepared.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    let stream = open_guarded(target, Path::new(&s), DELETE.0)?;
    mark_removed(&stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt};

    #[test]
    fn reviewed_native_handles_cannot_retarget_attributes_or_zone_streams_after_opening() {
        let root = std::env::temp_dir().join(format!(
            "lucis-properties-handles-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        eprintln!("Owned native Properties fixture: {}", root.display());
        let name = OsString::from_wide(&[0xd800, b'.'.into(), b' '.into()]);
        let original = root.join(name);
        let moved = root.join("moved");
        super::super::osfs::write(&original, b"owned original").unwrap();
        let zone_path = |path: &Path| {
            let mut value = super::super::os_path(path).as_os_str().to_owned();
            value.push(":Zone.Identifier");
            std::path::PathBuf::from(value)
        };
        fs::write(zone_path(&original), b"owned original zone").unwrap();
        let target = FileReference::open(&original).unwrap();
        let attributes = open_guarded(&target, &original, FILE_WRITE_ATTRIBUTES.0).unwrap();
        let zone = open_guarded(&target, &zone_path(&original), DELETE.0).unwrap();
        super::super::osfs::rename(&original, &moved).unwrap();
        super::super::osfs::write(&original, b"owned replacement").unwrap();
        fs::write(zone_path(&original), b"owned replacement zone").unwrap();

        mark_removed(&zone).unwrap();
        drop(zone);
        let before = fs::metadata(&moved).unwrap();
        let times = (before.created().unwrap(), before.modified().unwrap());
        set_attr_file(&attributes, READONLY, true).unwrap();
        drop(attributes);
        assert!(fs::metadata(&moved).unwrap().permissions().readonly());
        let after = fs::metadata(&moved).unwrap();
        assert_eq!((after.created().unwrap(), after.modified().unwrap()), times);
        assert!(
            !super::super::osfs::metadata(&original)
                .unwrap()
                .permissions()
                .readonly()
        );
        assert_eq!(
            fs::metadata(zone_path(&moved)).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            fs::read(zone_path(&original)).unwrap(),
            b"owned replacement zone"
        );
        assert_eq!(fs::read(&moved).unwrap(), b"owned original");
        assert_eq!(
            super::super::osfs::read(&original).unwrap(),
            b"owned replacement"
        );
        assert!(set_attr_guarded(&target, &original, HIDDEN, true).is_err());
        assert!(unblock_guarded(&target, &original).is_err());
        set_attr_guarded(&target, &moved, READONLY, false).unwrap();
        drop(target);
        super::super::osfs::remove_file(&original).unwrap();
        fs::remove_file(&moved).unwrap();
        fs::remove_dir(&root).unwrap();
        assert!(!root.exists());
    }
}
