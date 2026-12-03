#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    ffi::OsStr,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
};

use myproject_storage::helper::{
    HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest, HelperResponse,
};
use windows::{
    Win32::{
        Storage::FileSystem::{
            CreateFileW, DeleteVolumeMountPointW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE,
            OPEN_EXISTING, SetVolumeMountPointW,
        },
        System::SystemInformation::GetWindowsDirectoryW,
    },
    core::PCWSTR,
};

fn main() {
    if let Err(error) = serve() {
        eprintln!("{error}");
    }
}

fn serve() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new("--pipe")) {
        return Err("The storage helper must be started by myProject.".into());
    }
    let Some(pipe_name) = args.next() else {
        return Err("The storage helper was not given a communication pipe.".into());
    };
    if args.next().is_some() {
        return Err("Unexpected storage helper arguments.".into());
    }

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

    let mut file = unsafe { File::from_raw_handle(handle.0) };
    const MAX_REQUEST_BYTES: u64 = 8192;
    let mut reader = BufReader::new(&mut file).take(MAX_REQUEST_BYTES + 1);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("Couldn't read the storage request: {e}"))?;
    drop(reader);
    let response = match line.len() as u64 {
        len if len > MAX_REQUEST_BYTES => HelperResponse {
            ok: false,
            message: "The storage request is too large.".into(),
        },
        _ => match serde_json::from_str::<HelperRequest>(&line) {
            Ok(request) => process_request(request),
            Err(e) => HelperResponse {
                ok: false,
                message: format!("Invalid storage request: {e}"),
            },
        },
    };
    serde_json::to_writer(&mut file, &response)
        .map_err(|e| format!("Couldn't send the result to the app: {e}"))?;
    file.write_all(b"\n")
        .and_then(|_| file.flush())
        .map_err(|e| format!("Couldn't finish the response: {e}"))?;
    Ok(())
}

fn process_request(request: HelperRequest) -> HelperResponse {
    if request.version != HELPER_PROTOCOL_VERSION {
        return HelperResponse {
            ok: false,
            message: format!("Unsupported helper protocol version {}.", request.version),
        };
    }
    let result = match request.action {
        HelperAction::SetMountPoint {
            volume_path,
            mount_point,
        } => set_mount_point(&volume_path, &mount_point),
        HelperAction::RemoveMountPoint { mount_point } => remove_mount_point(&mount_point),
    };
    match result {
        Ok(()) => HelperResponse {
            ok: true,
            message: "Storage mount point updated.".into(),
        },
        Err(message) => HelperResponse { ok: false, message },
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
