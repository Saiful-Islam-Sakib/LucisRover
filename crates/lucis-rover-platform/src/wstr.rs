use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub fn wide_checked(value: impl AsRef<OsStr>) -> io::Result<Vec<u16>> {
    let value = wide(value);
    if value[..value.len() - 1].contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a native string contains a null character",
        ));
    }
    Ok(value)
}

/// Retains the extended prefix needed for long paths and names Win32 would otherwise mangle.
pub fn wide_path(path: &Path) -> Vec<u16> {
    wide(lucis_rover_core::path::os_path(path).as_os_str())
}

pub fn wide_path_checked(path: &Path) -> io::Result<Vec<u16>> {
    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a native path contains a null character",
        ));
    }
    Ok(wide_path(path))
}

pub fn from_wide(value: &[u16]) -> String {
    from_wide_os(value).to_string_lossy().into_owned()
}

pub fn from_wide_os(value: &[u16]) -> OsString {
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    OsString::from_wide(&value[..end])
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    use super::*;

    #[test]
    fn preserves_non_unicode_windows_names() {
        let name = OsString::from_wide(&[0xd800, b'x' as u16]);
        assert_eq!(wide(&name), [0xd800, b'x' as u16, 0]);
    }

    #[test]
    fn path_encoding_keeps_extended_name_semantics() {
        let path = Path::new(r"C:\folder\CON");
        assert_eq!(
            wide_path(path),
            wide(lucis_rover_core::path::os_path(path).as_os_str())
        );
        assert!(from_wide(&wide_path(path)).starts_with(r"\\?\"));
    }
}
