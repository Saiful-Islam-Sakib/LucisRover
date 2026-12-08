use std::io;

use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR},
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::w,
};

/// Other programs still have to opt in; their API/filesystem limits remain.
pub fn long_paths_enabled() -> io::Result<bool> {
    let mut value = 0_u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the key/value strings are terminated constants and both DWORD outputs
    // remain valid throughout the synchronous registry query.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\FileSystem"),
            w!("LongPathsEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    decode(result, value, size)
}

fn decode(status: WIN32_ERROR, value: u32, size: u32) -> io::Result<bool> {
    if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].contains(&status) {
        return Ok(false);
    }
    status.ok().map_err(crate::error::io_error)?;
    if size != size_of::<u32>() as u32 || value > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "LongPathsEnabled is not a valid zero/one DWORD.",
        ));
    }
    Ok(value == 1)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_MORE_DATA, ERROR_SUCCESS};

    use super::*;

    #[test]
    fn registry_failures_and_invalid_values_are_not_reported_as_disabled() {
        assert_eq!(
            decode(ERROR_ACCESS_DENIED, 0, 4).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(decode(ERROR_MORE_DATA, 0, 4).is_err());
        assert!(decode(ERROR_SUCCESS, 1, 2).is_err());
        assert!(decode(ERROR_SUCCESS, 2, 4).is_err());
        assert!(!decode(ERROR_FILE_NOT_FOUND, 0, 0).unwrap());
        assert!(!decode(ERROR_SUCCESS, 0, 4).unwrap());
        assert!(decode(ERROR_SUCCESS, 1, 4).unwrap());
    }
}
