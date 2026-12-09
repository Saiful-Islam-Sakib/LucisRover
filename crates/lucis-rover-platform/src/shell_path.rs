//! Checked native shell paths and owned item identifiers.

use crate::wstr;
use std::{
    io,
    path::{Component, Path},
};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{Common::ITEMIDLIST, SHParseDisplayName},
    },
    core::PCWSTR,
};

pub fn parsing_path(path: &Path) -> io::Result<Vec<u16>> {
    let path = lucis_rover_core::path::plain_path(path.to_path_buf());
    let wide = wstr::wide_checked(&path)?;
    if path.components().any(|component| {
        matches!(component, Component::Normal(name)
            if lucis_rover_core::path::is_special_name(&name.to_string_lossy()))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The Windows shell can't safely address literal device, trailing-dot or trailing-space names. Use Lucis Rover's built-in file operations instead.",
        ));
    }
    Ok(wide)
}

pub(crate) struct ItemIdList(*mut ITEMIDLIST);

impl ItemIdList {
    pub(crate) fn parse(path: &Path) -> io::Result<Self> {
        let wide = parsing_path(path)?;
        let mut item = Self(std::ptr::null_mut());
        // SAFETY: The checked input remains live; this guard owns even a partial native output.
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut item.0, 0, None) }
            .map_err(crate::error::io_error)?;
        if item.0.is_null() {
            return Err(io::Error::other(
                "Windows returned an empty shell identifier.",
            ));
        }
        Ok(item)
    }

    pub(crate) fn as_ptr(&self) -> *const ITEMIDLIST {
        self.0
    }
}

impl Drop for ItemIdList {
    fn drop(&mut self) {
        // SAFETY: SHParseDisplayName transfers this task allocation, including partial output.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}
