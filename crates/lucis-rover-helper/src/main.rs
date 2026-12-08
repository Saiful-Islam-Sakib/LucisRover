#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    ffi::OsStr,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    mem::size_of,
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    process::{Command, Output},
    time::Duration,
};

use lucis_rover_platform::process::{self, MAX_OUTPUT, MutationOutput, RunError};
use lucis_rover_storage::helper::{
    HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest, HelperResponse, MAX_REQUEST_BYTES,
    MAX_RESPONSE_BYTES,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            CreateFileW, DeleteVolumeMountPointW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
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

mod diskadmin;

fn main() -> std::process::ExitCode {
    match serve() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn serve() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let drives = match args.next().as_deref() {
        Some(a) if a == OsStr::new("--pipe") => None,
        Some(a) if a == OsStr::new("--index-pipe") => {
            let list = args
                .next()
                .and_then(|d| d.into_string().ok())
                .unwrap_or_default();
            if list.is_empty() || list.len() > 26 || !list.chars().all(|c| c.is_ascii_uppercase()) {
                return Err("Invalid drives to index.".into());
            }
            Some(list)
        }
        _ => return Err("The storage helper must be started by Lucis Rover.".into()),
    };
    let Some(pipe_name) = args.next() else {
        return Err("The storage helper was not given a communication pipe.".into());
    };
    if args.next().is_some() {
        return Err("Unexpected storage helper arguments.".into());
    }
    let mut file = connect_pipe(&pipe_name)?;
    match drives {
        Some(list) => send_file_tables(&mut file, &list),
        None => serve_request(&mut file),
    }
}

/// Streams the MFT records of each drive in `list` (read-only enumeration).
fn send_file_tables(file: &mut File, list: &str) -> Result<(), String> {
    let send = |e: std::io::Error| format!("Couldn't send the file table: {e}");
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    for drive in list.chars() {
        let mut write_err = None;
        let result = lucis_rover_index::ntfs::enumerate(drive, |rec| {
            match lucis_rover_index::ntfs::write_record(&mut out, &rec) {
                Ok(()) => true,
                Err(e) => {
                    write_err = Some(e);
                    false
                }
            }
        });
        if let Some(e) = write_err {
            return Err(send(e));
        }
        lucis_rover_index::ntfs::write_end(&mut out, result.err().as_deref()).map_err(send)?;
    }
    out.flush().map_err(send)
}

fn connect_pipe(pipe_name: &OsStr) -> Result<File, String> {
    let pipe_name: Vec<u16> = pipe_name.encode_wide().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(pipe_name.as_ptr()),
            0x8000_0000 | 0x4000_0000,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't connect to the app: {e}"))?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

fn serve_request(file: &mut File) -> Result<(), String> {
    let response = match request_from_reader(&mut *file) {
        Ok(request) => process_request(request),
        Err(message) => HelperResponse { ok: false, message },
    };
    let bytes = response_bytes(response)?;
    file.write_all(&bytes)
        .map_err(|e| format!("Couldn't send the result to the app: {e}"))?;
    file.flush()
        .map_err(|e| format!("Couldn't finish the response: {e}"))?;
    Ok(())
}

fn request_from_reader(reader: impl Read) -> Result<HelperRequest, String> {
    let mut line = Vec::new();
    BufReader::new(reader)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|error| format!("Couldn't read the storage request: {error}"))?;
    if line.len() > MAX_REQUEST_BYTES {
        return Err("The storage request is too large.".into());
    }
    if !line.ends_with(b"\n") {
        return Err("No complete storage request frame was received; nothing was started.".into());
    }
    serde_json::from_slice(&line).map_err(|error| format!("Invalid storage request: {error}"))
}

fn response_bytes(response: HelperResponse) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec(&response)
        .map_err(|error| format!("Couldn't encode the helper response: {error}"))?;
    if bytes.len() >= MAX_RESPONSE_BYTES {
        bytes = serde_json::to_vec(&HelperResponse {
            ok: response.ok,
            message: if response.ok {
                "The storage action completed, but its response exceeded its byte limit. Refresh to inspect the result."
            } else {
                "The storage helper error exceeded its byte limit. The action may have partially completed; rescan before retrying."
            }.into(),
        })
        .map_err(|error| format!("Couldn't encode the bounded helper error: {error}"))?;
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn process_request(request: HelperRequest) -> HelperResponse {
    if request.version != HELPER_PROTOCOL_VERSION {
        return HelperResponse {
            ok: false,
            message: format!("Unsupported helper protocol version {}.", request.version),
        };
    }
    let answer = match &request.action {
        HelperAction::ReadDriveHealth { disk_number } => Some(read_drive_health(*disk_number)),
        HelperAction::AttachLinuxDisk { disk_number } => {
            Some(change_linux_disk(*disk_number, true))
        }
        HelperAction::DetachLinuxDisk { disk_number } => {
            Some(change_linux_disk(*disk_number, false))
        }
        HelperAction::FormatPartition { .. }
        | HelperAction::CreatePartition { .. }
        | HelperAction::DeletePartition { .. }
        | HelperAction::ResizePartition { .. }
        | HelperAction::InitializeDisk { .. } => Some(diskadmin::run(&request.action)),
        _ => None,
    };
    if let Some(answer) = answer {
        return match answer {
            Ok(message) => HelperResponse { ok: true, message },
            Err(message) => HelperResponse { ok: false, message },
        };
    }
    let result = match request.action {
        HelperAction::SetMountPoint {
            volume_path,
            mount_point,
        } => set_mount_point(&volume_path, &mount_point),
        HelperAction::RemoveMountPoint { mount_point } => remove_mount_point(&mount_point),
        _ => unreachable!("answered above"),
    };
    match result {
        Ok(()) => HelperResponse {
            ok: true,
            message: "Storage mount point updated.".into(),
        },
        Err(message) => HelperResponse { ok: false, message },
    }
}

/// Reads Windows' reliability counters for one disk (needs admin) and returns them as a JSON
/// `SmartReport`. Read-only.
fn read_drive_health(disk_number: u32) -> Result<String, String> {
    read_drive_health_using(disk_number, |command, timeout, limit| {
        process::capture_bytes(command, timeout, None, limit)
    })
}

fn read_drive_health_using(
    disk_number: u32,
    run: impl FnOnce(&mut Command, Duration, usize) -> Result<Output, RunError>,
) -> Result<String, String> {
    let script = format!(
        "$d = Get-PhysicalDisk | Where-Object {{ $_.DeviceId -eq '{disk_number}' }}; \
         if (-not $d) {{ exit 2 }}; \
         $d | Get-StorageReliabilityCounter | Select-Object Temperature, TemperatureMax, \
         Wear, PowerOnHours, ReadErrorsTotal, ReadErrorsUncorrected, WriteErrorsTotal, \
         WriteErrorsUncorrected, StartStopCycleCount, LoadUnloadCycleCount | \
         ConvertTo-Json -Compress"
    );
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    let output = run(&mut command, Duration::from_secs(30), MAX_OUTPUT)
        .map_err(|error| format!("Couldn't read the drive's health counters: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Windows couldn't read this drive's health counters. {}",
            process_message(&output.stderr, &output.stdout)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let counters: lucis_rover_storage::smart::ReliabilityCounters =
        serde_json::from_str(text.trim())
            .map_err(|_| "This drive doesn't report health counters to Windows.".to_owned())?;
    let report = lucis_rover_storage::smart::SmartReport::from(counters);
    serde_json::to_string(&report).map_err(|e| e.to_string())
}

const TRUNCATED_OUTPUT: &str =
    "Additional command output was discarded at its byte limit; the command was allowed to finish.";

fn run_mutating_command(command: &mut Command) -> Result<MutationOutput, String> {
    run_mutating_command_using(command, process::capture_mutation)
}

fn run_mutating_command_using(
    command: &mut Command,
    run: impl FnOnce(&mut Command, usize) -> Result<MutationOutput, RunError>,
) -> Result<MutationOutput, String> {
    run(command, MAX_OUTPUT).map_err(|error| format!(
        "Couldn't complete the storage command: {error} Its effects are unconfirmed; rescan before retrying."
    ))
}

fn mutation_message(output: &MutationOutput) -> String {
    let message = process_message(&output.output.stderr, &output.output.stdout);
    if output.truncated {
        format!("{message} {TRUNCATED_OUTPUT}")
    } else {
        message
    }
}

fn linux_disk_command(disk_number: u32, attach: bool) -> Command {
    let path = format!(r"\\.\PHYSICALDRIVE{disk_number}");
    let mut command = Command::new("wsl.exe");
    if attach {
        command.args(["--mount", &path, "--bare"]);
    } else {
        command.args(["--unmount", &path]);
    }
    command
}

fn change_linux_disk(disk_number: u32, attach: bool) -> Result<String, String> {
    validate_linux_disk(disk_number)?;
    let path = format!(r"\\.\PHYSICALDRIVE{disk_number}");
    let captured =
        run_mutating_command(&mut linux_disk_command(disk_number, attach)).map_err(|error| {
            format!(
                "{error} Stopping a Windows WSL client does not prove a Linux-side action stopped."
            )
        })?;
    if captured.output.status.success() {
        let message = if attach {
            "The physical disk is attached to WSL."
        } else {
            "The physical disk is detached from WSL."
        };
        Ok(if captured.truncated {
            format!("{message} {TRUNCATED_OUTPUT}")
        } else {
            message.into()
        })
    } else if attach {
        Err(format!(
            "WSL couldn't attach {path}. The disk must not be in use by Windows; USB/SD devices and the Windows system disk aren't supported. {}",
            mutation_message(&captured)
        ))
    } else {
        Err(format!(
            "WSL couldn't detach {path}. Confirm no Linux files are open and unmount the filesystem first. {}",
            mutation_message(&captured)
        ))
    }
}

fn validate_linux_disk(disk_number: u32) -> Result<(), String> {
    let path = wide(&format!(r"\\.\PHYSICALDRIVE{disk_number}"));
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

fn windows_mounted_disks() -> Result<Vec<u32>, String> {
    let mut name = vec![0u16; 64];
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

fn windows_system_disks() -> Result<Vec<u32>, String> {
    let mut system_dir = vec![0u16; 32_768];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut system_dir)) } as usize;
    if !(3..system_dir.len()).contains(&n) {
        return Err("Couldn't identify the Windows system volume.".into());
    }
    let mut volume_root = vec![0u16; 32_768];
    unsafe { GetVolumePathNameW(PCWSTR(system_dir.as_ptr()), &mut volume_root) }
        .map_err(|e| format!("Couldn't identify the Windows system volume: {e}"))?;
    let mut volume_name = vec![0u16; 128];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(volume_root.as_ptr()), &mut volume_name) }
        .map_err(|e| format!("Couldn't identify the Windows system disk: {e}"))?;
    let name_end = volume_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(volume_name.len());
    let volume_name = String::from_utf16_lossy(&volume_name[..name_end]);
    let path = wide(volume_name.trim_end_matches('\\'));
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

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct VolumeSearch(HANDLE);

impl Drop for VolumeSearch {
    fn drop(&mut self) {
        unsafe {
            let _ = FindVolumeClose(self.0);
        }
    }
}

fn read<T: Copy>(bytes: &[u8], offset: usize) -> Option<T> {
    (bytes.len() >= offset.checked_add(size_of::<T>())?)
        .then(|| unsafe { std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast()) })
}

fn process_message(stderr: &[u8], stdout: &[u8]) -> String {
    let bytes = if stderr.is_empty() { stdout } else { stderr };
    let text = process::decode_windows_text(bytes);
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if text.is_empty() {
        "No additional details were provided.".into()
    } else {
        text.to_owned()
    }
}

fn set_mount_point(volume: &str, mount_point: &str) -> Result<(), String> {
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
    unsafe { SetVolumeMountPointW(PCWSTR(mount_w.as_ptr()), PCWSTR(volume_w.as_ptr())) }
        .map_err(|e| format!("Couldn't assign {mount_point}: {e}"))
}

fn remove_mount_point(mount_point: &str) -> Result<(), String> {
    if !valid_mount_point(mount_point) {
        return Err("The selected mount point is invalid.".into());
    }
    if is_windows_root(mount_point)? {
        return Err("Removing the Windows system drive mount point is blocked.".into());
    }
    let mount_w = wide(mount_point);
    unsafe { DeleteVolumeMountPointW(PCWSTR(mount_w.as_ptr())) }
        .map_err(|e| format!("Couldn't remove {mount_point}: {e}"))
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::ExitStatusExt;

    #[test]
    fn mutation_capture_preserves_status_unicode_diagnostics_and_output_limit_notices() {
        let text = "Error: \u{00e9} \u{65e5}\u{5fd7} \u{1f600}";
        for attach in [false, true] {
            let mut command = linux_disk_command(23, attach);
            let captured = run_mutating_command_using(&mut command, |command, limit| {
                assert_eq!(command.get_program(), "wsl.exe");
                let expected = if attach {
                    vec!["--mount", r"\\.\PHYSICALDRIVE23", "--bare"]
                } else {
                    vec!["--unmount", r"\\.\PHYSICALDRIVE23"]
                };
                assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
                assert_eq!(limit, MAX_OUTPUT);
                Ok(MutationOutput {
                    output: Output {
                        status: std::process::ExitStatus::from_raw(7),
                        stdout: vec![],
                        stderr: text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                    },
                    truncated: true,
                })
            })
            .unwrap();
            assert_eq!(captured.output.status.code(), Some(7));
            let message = mutation_message(&captured);
            assert!(message.contains(text));
            assert!(message.contains("allowed to finish"));
        }
    }

    #[test]
    fn mutation_capture_failures_do_not_claim_that_storage_was_unchanged() {
        let error = run_mutating_command_using(&mut Command::new("owned-fake"), |_, _| {
            Err(RunError::Io {
                operation: "read owned fake output",
                source: std::io::Error::other("injected pipe failure"),
            })
        })
        .unwrap_err();
        assert!(error.contains("injected pipe failure"));
        assert!(error.contains("effects are unconfirmed"));
    }

    #[test]
    fn only_a_complete_bounded_request_frame_can_be_dispatched() {
        let request = HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action: HelperAction::ReadDriveHealth { disk_number: 7 },
        };
        let mut bytes = serde_json::to_vec(&request).unwrap();
        assert!(
            request_from_reader(bytes.as_slice())
                .unwrap_err()
                .contains("complete")
        );
        bytes.push(b'\n');
        assert_eq!(request_from_reader(bytes.as_slice()).unwrap(), request);
        assert!(
            request_from_reader(vec![b'x'; MAX_REQUEST_BYTES + 1].as_slice())
                .unwrap_err()
                .contains("too large")
        );
        for ok in [false, true] {
            let bytes = response_bytes(HelperResponse {
                ok,
                message: "x".repeat(MAX_RESPONSE_BYTES),
            })
            .unwrap();
            assert!(bytes.len() <= MAX_RESPONSE_BYTES && bytes.ends_with(b"\n"));
            let response: HelperResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(response.ok, ok);
            assert!(response.message.contains("byte limit"));
        }
    }

    #[test]
    fn health_commands_use_private_job_capture_with_time_and_output_bounds() {
        let json = read_drive_health_using(7, |command, timeout, limit| {
            assert_eq!(command.get_program(), "powershell.exe");
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(&args[..3], ["-NoProfile", "-NonInteractive", "-Command"]);
            let script = args[3].to_str().unwrap();
            assert!(script.contains("$_.DeviceId -eq '7'"));
            assert!(script.contains("Get-StorageReliabilityCounter"));
            assert_eq!(timeout, Duration::from_secs(30));
            assert_eq!(limit, MAX_OUTPUT);
            Ok(Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: br#"{"Temperature":35,"ReadErrorsTotal":4}"#.to_vec(),
                stderr: vec![],
            })
        })
        .unwrap();
        let report: lucis_rover_storage::smart::SmartReport = serde_json::from_str(&json).unwrap();
        assert_eq!(report.temperature_c, Some(35));
        assert_eq!(report.read_errors_total, Some(4));
    }

    #[test]
    fn health_capture_and_native_failures_are_explicit() {
        for error in [
            RunError::TimedOut,
            RunError::OutputLimit { limit: MAX_OUTPUT },
        ] {
            let expected = error.to_string();
            let message = read_drive_health_using(7, |_, _, _| Err(error)).unwrap_err();
            assert!(message.contains(&expected));
        }
        let error = read_drive_health_using(7, |_, _, _| {
            Ok(Output {
                status: std::process::ExitStatus::from_raw(2),
                stdout: vec![],
                stderr: vec![],
            })
        })
        .unwrap_err();
        assert!(error.contains("Windows couldn't read"));
        assert!(error.contains("No additional details"));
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

    #[test]
    fn invalid_requests_do_not_reach_windows_mount_apis() {
        let response = process_request(HelperRequest {
            version: HELPER_PROTOCOL_VERSION + 1,
            action: HelperAction::RemoveMountPoint {
                mount_point: r"C:\".into(),
            },
        });
        assert!(!response.ok);
        assert!(response.message.contains("version"));

        let response = process_request(HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action: HelperAction::SetMountPoint {
                volume_path: r"\\.\PhysicalDrive0".into(),
                mount_point: r"R:\".into(),
            },
        });
        assert!(!response.ok);
        assert!(response.message.contains("volume identifier"));
    }
}
