use super::{DriveInfo, DriveKind};
use crate::{error::io_error, wstr};
use lucis_rover_core::tasks::CancelToken;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH, ERROR_FILE_NOT_FOUND, ERROR_NETNAME_DELETED,
            ERROR_NO_MEDIA_IN_DRIVE, ERROR_NO_NET_OR_BAD_PATH, ERROR_NOT_READY,
            ERROR_PATH_NOT_FOUND,
        },
        Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW},
    },
    core::PCWSTR,
};

mod registry;

const WSL_ROOT: &str = r"\\wsl.localhost\";
const MAX_ENTRIES: usize = 4_096;
const MAX_NAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 12;

#[derive(Debug)]
pub struct Discovery<T> {
    pub items: Vec<T>,
    /// At most twelve diagnostics followed by an explicit omission notice.
    pub errors: Vec<String>,
    pub cancelled: bool,
}

impl<T> Default for Discovery<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            errors: Vec::new(),
            cancelled: false,
        }
    }
}

impl<T> Discovery<T> {
    fn error(&mut self, message: String) {
        if self.errors.len() < MAX_DIAGNOSTICS {
            self.errors.push(message);
        } else if self.errors.len() == MAX_DIAGNOSTICS {
            self.errors
                .push("Further location diagnostics were omitted.".into());
        }
    }
}

trait DriveSource {
    fn mask(&mut self) -> io::Result<u32>;
    fn kind(&mut self, root: &Path) -> u32;
    fn volume(&mut self, root: &Path) -> io::Result<(String, String)>;
    fn space(&mut self, root: &Path) -> io::Result<(u64, u64)>;
}

struct NativeDrives;

impl DriveSource for NativeDrives {
    fn mask(&mut self) -> io::Result<u32> {
        let mask = crate::fs::volume::logical_drive_mask();
        if mask == 0 {
            let error = io::Error::last_os_error();
            return Err(if error.raw_os_error() == Some(0) {
                io::Error::other("Windows returned no drive mask or failure diagnostic")
            } else {
                error
            });
        }
        Ok(mask)
    }

    fn kind(&mut self, root: &Path) -> u32 {
        let root = wstr::wide(root);
        // SAFETY: The internally constructed drive root is terminated and remains live.
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }
    }

    fn volume(&mut self, root: &Path) -> io::Result<(String, String)> {
        let root = wstr::wide(root);
        let (mut label, mut filesystem) = ([0u16; 261], [0u16; 261]);
        // SAFETY: The terminated root and both output slices remain live for the call.
        unsafe {
            GetVolumeInformationW(
                PCWSTR(root.as_ptr()),
                Some(&mut label),
                None,
                None,
                None,
                Some(&mut filesystem),
            )
        }
        .map_err(io_error)?;
        Ok((wstr::from_wide(&label), wstr::from_wide(&filesystem)))
    }

    fn space(&mut self, root: &Path) -> io::Result<(u64, u64)> {
        let root = wstr::wide(root);
        let (mut free, mut total) = (0, 0);
        // SAFETY: The terminated root and initialized scalar outputs remain live.
        unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root.as_ptr()),
                Some(&mut free),
                Some(&mut total),
                None,
            )
        }
        .map_err(io_error)?;
        Ok((free, total))
    }
}

/// Readable drive facts plus partial diagnostics. Native calls are boundary-cancellable only.
pub fn drives(cancel: &CancelToken) -> Discovery<DriveInfo> {
    collect_drives(cancel, &mut NativeDrives)
}

fn collect_drives(cancel: &CancelToken, source: &mut impl DriveSource) -> Discovery<DriveInfo> {
    let mut report = Discovery::default();
    if cancel.is_cancelled() {
        report.cancelled = true;
        return report;
    }
    let mask = match source.mask() {
        Ok(mask) => mask,
        Err(error) => {
            report.error(format!("Couldn't enumerate drive letters: {error}"));
            return report;
        }
    };
    for i in 0..26u8 {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root = PathBuf::from(format!("{letter}:\\"));
        let kind = match source.kind(&root) {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            6 => DriveKind::Ram,
            _ => {
                report.error(format!(
                    "Windows couldn't determine the type of {letter}:\\."
                ));
                DriveKind::Unknown
            }
        };
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let (label, filesystem) = match source.volume(&root) {
            Ok(info) => info,
            Err(error) => {
                if !empty_media(kind, &error) {
                    report.error(format!("Couldn't inspect {letter}:\\: {error}"));
                }
                (String::new(), String::new())
            }
        };
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let space = match source.space(&root) {
            Ok(space) => Some(space),
            Err(error) => {
                if !empty_media(kind, &error) {
                    report.error(format!("Couldn't read free space for {letter}:\\: {error}"));
                }
                None
            }
        };
        report.items.push(DriveInfo {
            root,
            letter,
            label,
            filesystem,
            kind,
            space,
        });
    }
    report.cancelled |= cancel.is_cancelled();
    report
}

fn empty_media(kind: DriveKind, error: &io::Error) -> bool {
    matches!(kind, DriveKind::Removable | DriveKind::Optical)
        && error.raw_os_error().is_some_and(|code| {
            [ERROR_NOT_READY.0, ERROR_NO_MEDIA_IN_DRIVE.0].contains(&(code as u32))
        })
}

/// Registered and running WSL distributions; opening a returned root may start its distribution.
pub fn wsl_distros(cancel: &CancelToken) -> Discovery<PathBuf> {
    collect_wsl(cancel, registry::read(cancel), || {
        std::fs::read_dir(WSL_ROOT)
            .map(|entries| entries.map(|entry| entry.map(|entry| entry.file_name())))
    })
}

fn collect_wsl<I: Iterator<Item = io::Result<OsString>>>(
    cancel: &CancelToken,
    registered: Discovery<OsString>,
    running: impl FnOnce() -> io::Result<I>,
) -> Discovery<PathBuf> {
    let Discovery {
        items: mut names,
        errors,
        cancelled,
    } = registered;
    let mut report = Discovery {
        errors,
        cancelled,
        ..Discovery::default()
    };
    let mut bytes = names.iter().map(|name| name.as_encoded_bytes().len()).sum();
    if !report.cancelled && !cancel.is_cancelled() {
        match running() {
            Ok(mut entries) => {
                for i in 0..=MAX_ENTRIES {
                    if cancel.is_cancelled() {
                        report.cancelled = true;
                        break;
                    }
                    let Some(entry) = entries.next() else {
                        break;
                    };
                    if i == MAX_ENTRIES {
                        report.error(format!(
                            "Running WSL discovery stopped after {MAX_ENTRIES} entries."
                        ));
                        break;
                    }
                    match entry {
                        Ok(name) => {
                            if !retain_name(&mut names, name, &mut bytes) {
                                report
                                    .error("WSL distribution names exceed the 8 MiB limit.".into());
                                break;
                            }
                        }
                        Err(error) => report
                            .error(format!("Couldn't read a running WSL distribution: {error}")),
                    }
                }
            }
            Err(error) if optional_wsl_root(&error) => {}
            Err(error) => {
                report.error(format!(
                    "Couldn't enumerate running WSL distributions: {error}"
                ));
            }
        }
    }
    names.sort_by_cached_key(|name| {
        let mut key = Vec::with_capacity(name.as_encoded_bytes().len());
        for chunk in name.as_encoded_bytes().utf8_chunks() {
            key.extend_from_slice(chunk.valid().to_lowercase().as_bytes());
            key.extend_from_slice(chunk.invalid());
        }
        key
    });
    let mut seen = std::collections::HashSet::new();
    for name in names {
        if valid_distribution_name(&name) {
            let key = name.as_encoded_bytes().to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let mut root = OsString::from(WSL_ROOT);
            root.push(name);
            report.items.push(PathBuf::from(root));
        } else {
            report.error(format!(
                "A registered or running WSL distribution has an invalid share name: {name:?}"
            ));
        }
    }
    report.cancelled |= cancel.is_cancelled();
    report
}

fn retain_name(names: &mut Vec<OsString>, name: OsString, bytes: &mut usize) -> bool {
    let length = name.as_encoded_bytes().len();
    if length > MAX_NAME_BYTES.saturating_sub(*bytes) {
        return false;
    }
    *bytes += length;
    names.push(name);
    true
}

fn valid_distribution_name(name: &std::ffi::OsStr) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !name.encode_wide().any(|unit| {
            unit < 32
                || b"\\/:<>\"|?*"
                    .iter()
                    .any(|&reserved| unit == reserved as u16)
        })
}

fn optional_wsl_root(error: &io::Error) -> bool {
    // A stopped or uninstalled WSL makes the \\wsl.localhost provider report these too.
    error.raw_os_error().is_some_and(|code| {
        [
            ERROR_FILE_NOT_FOUND.0,
            ERROR_PATH_NOT_FOUND.0,
            ERROR_BAD_NETPATH.0,
            ERROR_BAD_NET_NAME.0,
            ERROR_NETNAME_DELETED.0,
            ERROR_NO_NET_OR_BAD_PATH.0,
        ]
        .contains(&(code as u32))
    })
}

#[cfg(test)]
mod tests;
