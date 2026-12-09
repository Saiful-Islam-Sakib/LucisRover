use super::{Discovery, MAX_ENTRIES, retain_name};
use crate::{error::io_error, wstr::wide_checked};
use lucis_rover_core::tasks::CancelToken;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStringExt,
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
        },
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
            RegGetValueW, RegOpenKeyExW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

const MAX_VALUE_UNITS: usize = 32_768;

trait Registry {
    fn subkey(&mut self, index: u32) -> io::Result<Option<OsString>>;
    fn name(&mut self, subkey: &OsStr) -> io::Result<OsString>;
    fn close(self) -> io::Result<()>;
}

struct NativeRegistry {
    key: HKEY,
    open: bool,
}

impl NativeRegistry {
    fn open() -> io::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: The constant path and output handle are live; success transfers ownership here.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss"),
                None,
                KEY_READ,
                &mut key,
            )
        }
        .ok()
        .map_err(io_error)?;
        Ok(Self { key, open: true })
    }

    fn release(&mut self) -> io::Result<()> {
        if self.open {
            self.open = false;
            // SAFETY: This guard owns the opened key and attempts its close only once.
            unsafe { RegCloseKey(self.key) }.ok().map_err(io_error)?;
        }
        Ok(())
    }
}

impl Drop for NativeRegistry {
    fn drop(&mut self) {
        if let Err(error) = self.release() {
            eprintln!("Couldn't close the WSL discovery registry key: {error}");
        }
    }
}

impl Registry for NativeRegistry {
    fn subkey(&mut self, index: u32) -> io::Result<Option<OsString>> {
        let mut buffer = [0u16; 256];
        let mut length = buffer.len() as u32;
        // SAFETY: The owned key remains open; buffer holds the supplied number of UTF-16 slots.
        let status = unsafe {
            RegEnumKeyExW(
                self.key,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(None);
        }
        status.ok().map_err(io_error)?;
        let length = length as usize;
        if length == 0 || length >= buffer.len() || buffer[..length].contains(&0) {
            return Err(io::Error::other(
                "Windows returned an invalid WSL registration key name",
            ));
        }
        Ok(Some(OsString::from_wide(&buffer[..length])))
    }

    fn name(&mut self, subkey: &OsStr) -> io::Result<OsString> {
        let subkey = wide_checked(subkey)?;
        let mut buffer = vec![0u16; MAX_VALUE_UNITS];
        let mut bytes = std::mem::size_of_val(buffer.as_slice()) as u32;
        // SAFETY: The key is owned/open, both strings are terminated, and buffer holds `bytes`.
        let status = unsafe {
            RegGetValueW(
                self.key,
                PCWSTR(subkey.as_ptr()),
                w!("DistributionName"),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status == ERROR_MORE_DATA {
            return Err(io::Error::other(
                "WSL distribution name exceeds the 64 KiB registry read limit",
            ));
        }
        status.ok().map_err(io_error)?;
        decode_name(&buffer, bytes)
    }

    fn close(mut self) -> io::Result<()> {
        self.release()
    }
}

pub(super) fn read(cancel: &CancelToken) -> Discovery<OsString> {
    read_using(cancel, NativeRegistry::open)
}

fn read_using<R: Registry>(
    cancel: &CancelToken,
    open: impl FnOnce() -> io::Result<R>,
) -> Discovery<OsString> {
    let mut report = Discovery::default();
    if cancel.is_cancelled() {
        report.cancelled = true;
        return report;
    }
    let mut registry = match open() {
        Ok(registry) => registry,
        Err(error)
            if error.raw_os_error().is_some_and(|code| {
                [ERROR_FILE_NOT_FOUND.0, ERROR_PATH_NOT_FOUND.0].contains(&(code as u32))
            }) =>
        {
            return report;
        }
        Err(error) => {
            report.error(format!(
                "Couldn't read registered WSL distributions: {error}"
            ));
            return report;
        }
    };
    let mut bytes = 0;
    for index in 0..=MAX_ENTRIES {
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let subkey = match registry.subkey(index as u32) {
            Ok(Some(subkey)) => subkey,
            Ok(None) => break,
            Err(error) => {
                report.error(format!("Couldn't enumerate WSL registrations: {error}"));
                break;
            }
        };
        if index == MAX_ENTRIES {
            report.error(format!(
                "WSL registry discovery stopped after {MAX_ENTRIES} entries."
            ));
            break;
        }
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        match registry.name(&subkey) {
            Ok(name) => {
                if !retain_name(&mut report.items, name, &mut bytes) {
                    report.error("WSL distribution names exceed the 8 MiB limit.".into());
                    break;
                }
            }
            Err(error) => {
                report.error(format!(
                    "Couldn't read WSL registration {subkey:?}: {error}"
                ));
            }
        }
    }
    if let Err(error) = registry.close() {
        report.error(format!(
            "Couldn't close the WSL discovery registry key: {error}"
        ));
    }
    report.cancelled |= cancel.is_cancelled();
    report
}

fn decode_name(buffer: &[u16], bytes: u32) -> io::Result<OsString> {
    let bytes = bytes as usize;
    if bytes < 4 || !bytes.is_multiple_of(2) || bytes > std::mem::size_of_val(buffer) {
        return Err(io::Error::other(
            "Windows returned an invalid WSL name byte length",
        ));
    }
    let units = &buffer[..bytes / 2];
    if units.last() != Some(&0) || units[..units.len() - 1].contains(&0) {
        return Err(io::Error::other(
            "Windows returned an invalid WSL name terminator",
        ));
    }
    Ok(OsString::from_wide(&units[..units.len() - 1]))
}

#[cfg(test)]
mod tests;
