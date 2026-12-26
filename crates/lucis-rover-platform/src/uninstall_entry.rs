//! The per-user Apps & features entry the installer writes (`HKCU\...\Uninstall\<id>`).
//! Only an existing per-user entry is read or changed; nothing is created and nothing needs
//! elevation. A per-machine entry (HKLM) is left to the installer.

use crate::{error::io_error, wstr::wide_checked};
use std::{ffi::OsString, io, os::windows::ffi::OsStringExt};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
            RegCloseKey, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
        },
    },
    core::PCWSTR,
};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\";
const MAX_VALUE_UNITS: usize = 32_768;

/// An open per-user uninstall entry.
pub struct UninstallEntry {
    key: HKEY,
}

impl UninstallEntry {
    /// Opens `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\<id>`, or `None` when
    /// there is no per-user entry with that id.
    pub fn open_user(id: &str) -> io::Result<Option<Self>> {
        if id.is_empty() || id.contains(['\\', '/', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "An uninstall entry id can't be empty or contain a path separator.",
            ));
        }
        let path = wide_checked(format!("{UNINSTALL}{id}"))?;
        let mut key = HKEY::default();
        // SAFETY: the path is NUL-terminated and outlives the call; success hands the key to us.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut key,
            )
        };
        if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        status.ok().map_err(io_error)?;
        Ok(Some(Self { key }))
    }

    /// A string value, or `None` when the entry has no value with that name.
    pub fn string(&self, name: &str) -> io::Result<Option<OsString>> {
        let name = wide_checked(name)?;
        let mut buffer = vec![0u16; MAX_VALUE_UNITS];
        let mut bytes = std::mem::size_of_val(buffer.as_slice()) as u32;
        // SAFETY: the key is open, the name is terminated, and the buffer holds `bytes` bytes.
        let status = unsafe {
            RegGetValueW(
                self.key,
                None,
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status == ERROR_MORE_DATA {
            return Err(io::Error::other(
                "An uninstall entry value is longer than the 64 KiB read limit.",
            ));
        }
        status.ok().map_err(io_error)?;
        let units = (bytes as usize / 2).min(buffer.len());
        let end = buffer[..units]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(units);
        Ok(Some(OsString::from_wide(&buffer[..end])))
    }

    /// Writes a string value.
    pub fn set_string(&self, name: &str, value: &str) -> io::Result<()> {
        let name = wide_checked(name)?;
        let value = wide_checked(value)?;
        let bytes: Vec<u8> = value.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        // SAFETY: the key is open with KEY_SET_VALUE, the name is terminated, and `bytes` is a
        // NUL-terminated UTF-16 string that outlives the call.
        unsafe { RegSetValueExW(self.key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)) }
            .ok()
            .map_err(io_error)
    }
}

impl Drop for UninstallEntry {
    fn drop(&mut self) {
        // SAFETY: this value owns the key opened in `open_user` and closes it once.
        if let Err(error) = unsafe { RegCloseKey(self.key) }.ok() {
            eprintln!("Couldn't close the uninstall entry registry key: {error}");
        }
    }
}
