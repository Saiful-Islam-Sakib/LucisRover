//! Native volume and long-name queries used by operation planning.

use crate::wstr::{from_wide, from_wide_os, wide_path};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use windows::{
    Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetLongPathNameW,
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    },
    core::PCWSTR,
};

const DRIVE_FIXED: u32 = 3;

/// Native logical-drive mask; zero indicates failure, preserving Windows' last-error diagnostic.
pub fn logical_drive_mask() -> u32 {
    // SAFETY: this scalar read has no pointers, handles or borrowed state.
    unsafe { GetLogicalDrives() }
}

/// Local fixed drive letters, excluding `subst` aliases of already indexed folders.
pub fn fixed_drives() -> Vec<char> {
    use windows::Win32::Storage::FileSystem::QueryDosDeviceW;

    let mask = logical_drive_mask();
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .filter(|&d| {
            let root: Vec<u16> = format!("{d}:\\").encode_utf16().chain([0]).collect();
            // SAFETY: the internally constructed terminated drive root remains live.
            if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
                return false;
            }
            let dev: Vec<u16> = format!("{d}:").encode_utf16().chain([0]).collect();
            let mut target = [0u16; 512];
            // SAFETY: the terminated device name and bounded initialized output remain live.
            let n = unsafe { QueryDosDeviceW(PCWSTR(dev.as_ptr()), Some(&mut target)) } as usize;
            !String::from_utf16_lossy(&target[..n.min(target.len())]).starts_with(r"\??\")
        })
        .collect()
}

/// The root of the volume holding `path` ("C:\", a mount folder, or "\\server\share\").
pub fn volume_root(path: &Path) -> Option<PathBuf> {
    let p = wide_path(path);
    let mut buf = [0u16; 1024];
    // SAFETY: The terminated input and bounded writable output remain live through the call.
    unsafe { GetVolumePathNameW(PCWSTR(p.as_ptr()), &mut buf) }.ok()?;
    Some(plain_path(from_wide_os(&buf)))
}

/// Drops the `\\?\` prefix [`wide_path`] may have added, so results look like ordinary paths.
fn plain_path(s: OsString) -> PathBuf {
    lucis_rover_core::path::plain_path(PathBuf::from(s))
}

pub fn volume_id(path: &Path) -> Option<String> {
    let root = volume_root(path)?;
    let r = wide_path(&root);
    let mut name = [0u16; 64];
    // SAFETY: The terminated volume root and writable GUID-name buffer remain live.
    if unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(r.as_ptr()), &mut name) }.is_ok() {
        Some(from_wide(&name))
    } else {
        Some(root.to_string_lossy().to_lowercase())
    }
}

pub fn free_space(path: &Path) -> Option<u64> {
    let p = wide_path(path);
    let mut free = 0u64;
    // SAFETY: The terminated path and writable free-byte counter remain live.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(p.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

pub fn is_fixed_drive(path: &Path) -> bool {
    let Some(root) = volume_root(path) else {
        return false;
    };
    let r = wide_path(&root);
    // SAFETY: The terminated volume root remains live and the API borrows no resources.
    unsafe { GetDriveTypeW(PCWSTR(r.as_ptr())) == DRIVE_FIXED }
}

/// Expands 8.3 short names. The path's parent must exist; the name itself may not.
pub fn long_path(path: &Path) -> PathBuf {
    let try_long = |p: &Path| -> Option<PathBuf> {
        let w = wide_path(p);
        // SAFETY: The terminated path remains live; this first call only requests capacity.
        let n = unsafe { GetLongPathNameW(PCWSTR(w.as_ptr()), None) };
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u16; n as usize];
        // SAFETY: The same terminated path and writable native-reported capacity remain live.
        let n = unsafe { GetLongPathNameW(PCWSTR(w.as_ptr()), Some(&mut buf)) } as usize;
        (n > 0 && n < buf.len()).then(|| plain_path(from_wide_os(&buf[..n])))
    };
    if let Some(p) = try_long(path) {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => {
            try_long(parent).map_or_else(|| path.to_path_buf(), |p| p.join(name))
        }
        _ => path.to_path_buf(),
    }
}
