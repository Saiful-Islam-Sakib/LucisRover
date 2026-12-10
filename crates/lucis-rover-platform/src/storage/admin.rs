//! Native validation and mount-point APIs for the administrator helper.

use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            CreateFileW, DeleteVolumeMountPointW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ,
            FILE_SHARE_WRITE, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
            GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
            GetVolumePathNamesForVolumeNameW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
            SetVolumeMountPointW,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{DISK_EXTENT, VOLUME_DISK_EXTENTS},
            SystemInformation::GetWindowsDirectoryW,
        },
    },
    core::PCWSTR,
};

use super::{Handle as OwnedHandle, read};
use crate::wstr::wide;

pub fn validate_linux_disk(
    disk_number: u32,
    expected_size: u64,
    expected_device_id: &str,
) -> Result<(), String> {
    validate_disk_identity(disk_number, expected_size, expected_device_id)?;
    let path = wide(format!(r"\\.\PHYSICALDRIVE{disk_number}"));
    // SAFETY: the terminated device path stays live and any returned handle has one owner.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("The selected physical disk isn't available: {e}"))?;
    drop(OwnedHandle(handle));
    if windows_system_disks()?.contains(&disk_number) {
        return Err("The Windows system disk is protected and cannot be attached to WSL.".into());
    }
    if windows_mounted_disks()?.contains(&disk_number) {
        return Err(
            "The selected disk has a volume mounted in Windows. Unmount it before using WSL."
                .into(),
        );
    }
    Ok(())
}

pub fn validate_disk_identity(
    disk_number: u32,
    expected_size: u64,
    expected_device_id: &str,
) -> Result<(), String> {
    if expected_device_id.is_empty() {
        return Err("The physical disk identity is unavailable. Rescan before using WSL.".into());
    }
    let device = super::devices()
        .into_iter()
        .find(|device| device.kind == super::FILE_DEVICE_DISK && device.number == disk_number)
        .ok_or_else(|| format!("Physical disk {disk_number} is no longer available."))?;
    if !device_identity_matches(&device.instance_id, expected_device_id) {
        return Err(
            "The physical disk identity changed since it was selected. Rescan before using WSL."
                .into(),
        );
    }
    let current = super::disk(&device)
        .ok_or_else(|| format!("Couldn't verify the identity of physical disk {disk_number}."))?;
    if current.size != expected_size {
        return Err(
            "The physical disk size changed since it was selected. Rescan before using WSL.".into(),
        );
    }
    Ok(())
}

fn device_identity_matches(actual: &str, expected: &str) -> bool {
    !expected.is_empty() && actual.eq_ignore_ascii_case(expected)
}

fn windows_mounted_disks() -> Result<Vec<u32>, String> {
    let mut name = vec![0u16; 64];
    // SAFETY: the initialized name buffer stays live; the search is retained by its exact guard.
    let search = unsafe { FindFirstVolumeW(&mut name) }
        .map_err(|e| format!("Couldn't inspect Windows volume mounts: {e}"))?;
    let search = VolumeSearch(search);
    let mut disks = Vec::new();
    loop {
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let volume = String::from_utf16_lossy(&name[..end]);
        let mut paths = vec![0u16; 128];
        let mut path_count = 0u32;
        loop {
            // SAFETY: the native volume name is terminated and both bounded output borrows
            // remain live. A larger required buffer is allocated before the next call.
            match unsafe {
                GetVolumePathNamesForVolumeNameW(
                    PCWSTR(name.as_ptr()),
                    Some(&mut paths),
                    &mut path_count,
                )
            } {
                Ok(()) => break,
                Err(error)
                    if error.code() == ERROR_MORE_DATA.to_hresult()
                        && path_count as usize > paths.len()
                        && path_count < 1 << 20 =>
                {
                    paths.resize(path_count as usize, 0);
                }
                Err(error) => {
                    return Err(format!("Couldn't inspect mounts for {volume}: {error}"));
                }
            }
        }
        if paths.first().is_some_and(|&c| c != 0) {
            disks.extend(volume_disk_numbers(&volume)?);
        }
        // SAFETY: the exact search handle and initialized output remain owned through this call.
        match unsafe { FindNextVolumeW(search.0, &mut name) } {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(error) => return Err(format!("Couldn't finish checking Windows mounts: {error}")),
        }
    }
    Ok(disks)
}

fn volume_disk_numbers(volume: &str) -> Result<Vec<u32>, String> {
    let path = wide(volume.trim_end_matches('\\'));
    // SAFETY: the terminated path stays live and a successful handle gets a single guard.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't inspect the mounted volume {volume}: {e}"))?;
    let handle = OwnedHandle(handle);
    let mut buffer = vec![0u64; 64];
    let mut returned = 0u32;
    // SAFETY: the handle remains owned and the initialized allocation/output count
    // remain exclusively borrowed for the synchronous native call.
    unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(buffer.as_mut_ptr().cast()),
            (buffer.len() * size_of::<u64>()) as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| format!("Couldn't determine the physical disk for {volume}: {e}"))?;
    // SAFETY: a successful IOCTL reports the bytes written within its supplied output.
    let bytes =
        unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), returned as usize) };
    let count = read::<u32>(bytes, 0)
        .ok_or_else(|| format!("Windows returned an invalid layout for {volume}."))?;
    let first = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
    if count as usize > bytes.len().saturating_sub(first) / size_of::<DISK_EXTENT>() {
        return Err(format!(
            "Windows returned an incomplete layout for {volume}."
        ));
    }
    let mut disks = Vec::new();
    for i in 0..count as usize {
        let extent = read::<DISK_EXTENT>(bytes, first + i * size_of::<DISK_EXTENT>())
            .ok_or_else(|| format!("Windows returned an incomplete layout for {volume}."))?;
        disks.push(extent.DiskNumber);
    }
    Ok(disks)
}

pub fn windows_system_disks() -> Result<Vec<u32>, String> {
    let mut system_dir = vec![0u16; 32_768];
    // SAFETY: the initialized UTF-16 output remains live for this bounded native query.
    let n = unsafe { GetWindowsDirectoryW(Some(&mut system_dir)) } as usize;
    if !(3..system_dir.len()).contains(&n) {
        return Err("Couldn't identify the Windows system volume.".into());
    }
    let mut volume_root = vec![0u16; 32_768];
    // SAFETY: the successful directory result is terminated and the output slice stays live.
    unsafe { GetVolumePathNameW(PCWSTR(system_dir.as_ptr()), &mut volume_root) }
        .map_err(|e| format!("Couldn't identify the Windows system volume: {e}"))?;
    let mut volume_name = vec![0u16; 128];
    // SAFETY: the successful root is terminated and the bounded output remains initialized/live.
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(volume_root.as_ptr()), &mut volume_name) }
        .map_err(|e| format!("Couldn't identify the Windows system disk: {e}"))?;
    let name_end = volume_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(volume_name.len());
    let volume_name = String::from_utf16_lossy(&volume_name[..name_end]);
    let path = wide(volume_name.trim_end_matches('\\'));
    // SAFETY: the terminated volume path stays live and the returned handle has one guard.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't inspect the Windows system disk: {e}"))?;
    let handle = OwnedHandle(handle);
    let mut buffer = vec![0u64; 64];
    let mut returned = 0u32;
    // SAFETY: the exact owned handle, initialized output and returned-count pointer
    // outlive this synchronous call, with the supplied allocation length.
    unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(buffer.as_mut_ptr().cast()),
            (buffer.len() * size_of::<u64>()) as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| format!("Couldn't determine which disk contains Windows: {e}"))?;
    // SAFETY: a successful IOCTL reports the bytes written within its supplied output.
    let bytes =
        unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), returned as usize) };
    let Some(count) = read::<u32>(bytes, 0) else {
        return Err("Windows returned an invalid system-disk layout.".into());
    };
    let first = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
    if count as usize > bytes.len().saturating_sub(first) / size_of::<DISK_EXTENT>() {
        return Err("Windows returned an incomplete system-disk layout.".into());
    }
    let mut disks = Vec::new();
    for i in 0..count as usize {
        if let Some(extent) = read::<DISK_EXTENT>(bytes, first + i * size_of::<DISK_EXTENT>()) {
            disks.push(extent.DiskNumber);
        }
    }
    if disks.is_empty() {
        return Err("Windows did not report the disk that contains its system volume.".into());
    }
    Ok(disks)
}

struct VolumeSearch(HANDLE);

impl Drop for VolumeSearch {
    fn drop(&mut self) {
        // SAFETY: this guard owns the successful FindFirstVolumeW search exactly once.
        unsafe {
            let _ = FindVolumeClose(self.0);
        }
    }
}

pub fn set_mount_point(volume: &str, mount_point: &str) -> Result<(), String> {
    if !valid_volume_path(volume) {
        return Err("The selected volume identifier is invalid.".into());
    }
    if !valid_mount_point(mount_point) {
        return Err("Choose a drive letter or an existing local folder mount point.".into());
    }
    if is_windows_root(mount_point)? {
        return Err("The Windows system drive mount point cannot be reassigned.".into());
    }
    let volume_w = wide(volume);
    let mount_w = wide(mount_point);
    // SAFETY: validation excludes NUL/invalid inputs; both terminated values stay live.
    unsafe { SetVolumeMountPointW(PCWSTR(mount_w.as_ptr()), PCWSTR(volume_w.as_ptr())) }
        .map_err(|e| format!("Couldn't assign {mount_point}: {e}"))
}

pub fn remove_mount_point(volume: &str, mount_point: &str) -> Result<(), String> {
    if !valid_volume_path(volume) {
        return Err("The selected volume identifier is invalid.".into());
    }
    if !valid_mount_point(mount_point) {
        return Err("The selected mount point is invalid.".into());
    }
    if is_windows_root(mount_point)? {
        return Err("Removing the Windows system drive mount point is blocked.".into());
    }
    let current_volume = volume_at_mount_point(mount_point)?;
    if !volume_identity_matches(&current_volume, volume) {
        return Err(
            "The volume at this mount point changed since it was selected. Rescan and try again."
                .into(),
        );
    }
    let mount_w = wide(mount_point);
    // SAFETY: validation excludes NUL/invalid inputs and the terminated value stays live.
    unsafe { DeleteVolumeMountPointW(PCWSTR(mount_w.as_ptr())) }
        .map_err(|e| format!("Couldn't remove {mount_point}: {e}"))
}

fn volume_at_mount_point(mount_point: &str) -> Result<String, String> {
    let mount_w = wide(mount_point);
    let mut volume = vec![0u16; 128];
    // SAFETY: the terminated mount point and initialized bounded output stay live.
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(mount_w.as_ptr()), &mut volume) }
        .map_err(|error| format!("Couldn't verify the volume at {mount_point}: {error}"))?;
    let end = volume
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(volume.len());
    Ok(String::from_utf16_lossy(&volume[..end]))
}

fn volume_identity_matches(actual: &str, expected: &str) -> bool {
    actual
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(expected.trim_end_matches('\\'))
}

fn valid_volume_path(path: &str) -> bool {
    path.strip_prefix(r"\\?\Volume{")
        .and_then(|s| s.strip_suffix(r"}\"))
        .is_some_and(|guid| {
            let parts: Vec<_> = guid.split('-').collect();
            [8, 4, 4, 4, 12].iter().zip(parts).all(|(&len, part)| {
                part.len() == len && part.bytes().all(|b| b.is_ascii_hexdigit())
            }) && guid.matches('-').count() == 4
        })
}

fn valid_mount_point(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return true;
    }
    if path.ends_with(r"\\") {
        return false;
    }
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && bytes.last() == Some(&b'\\')
        && !path[3..].trim_end_matches('\\').split('\\').any(|part| {
            matches!(part, "" | "." | "..")
                || part.ends_with(['.', ' '])
                || part.chars().any(|c| {
                    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/')
                })
        })
}

fn is_windows_root(mount_point: &str) -> Result<bool, String> {
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: the initialized output slice remains live for this bounded native query.
    let length = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    if !(3..=buffer.len()).contains(&length) {
        return Err(format!(
            "Couldn't verify the Windows system drive: {}",
            windows::core::Error::from_thread()
        ));
    }
    let root = String::from_utf16_lossy(&buffer[..3]);
    Ok(mount_point.eq_ignore_ascii_case(&root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_identity_comparison_requires_a_nonempty_exact_pnp_identifier() {
        assert!(device_identity_matches(
            r"SCSI\Disk&Ven_Test",
            r"scsi\disk&ven_test"
        ));
        assert!(!device_identity_matches(
            r"SCSI\Disk&Ven_Other",
            r"SCSI\Disk&Ven_Test"
        ));
        assert!(!device_identity_matches(r"SCSI\Disk&Ven_Test", ""));
    }

    #[test]
    fn delayed_volume_removal_requires_the_same_volume_guid() {
        assert!(volume_identity_matches(
            r"\\?\Volume{00000000-0000-0000-0000-000000000001}\",
            r"\\?\Volume{00000000-0000-0000-0000-000000000001}"
        ));
        assert!(!volume_identity_matches(
            r"\\?\Volume{00000000-0000-0000-0000-000000000002}\",
            r"\\?\Volume{00000000-0000-0000-0000-000000000001}\"
        ));
    }

    #[test]
    fn validates_only_volume_guids_and_local_mount_points() {
        assert!(valid_volume_path(
            r"\\?\Volume{00000000-0000-0000-0000-000000000001}\"
        ));
        assert!(!valid_volume_path(r"\\.\PhysicalDrive0"));
        assert!(!valid_volume_path(r"\\?\Volume{not-a-guid}\"));
        assert!(valid_mount_point(r"R:\"));
        assert!(valid_mount_point(r"C:\mnt\data\"));
        assert!(!valid_mount_point(r"\\server\share\"));
        assert!(!valid_mount_point(r"C:\mnt\..\Windows\"));
        assert!(!valid_mount_point(r"C:\mnt\.\Windows\"));
        assert!(!valid_mount_point("C:\\mnt\\\0hidden\\"));
        assert!(!valid_mount_point(r"C:\mnt\\"));
        assert!(!valid_mount_point(r"C:\mnt.\"));
        assert!(!valid_mount_point(r"C:\mnt"));
    }
}
