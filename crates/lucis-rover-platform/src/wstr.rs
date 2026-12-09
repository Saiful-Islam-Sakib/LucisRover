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

/// Quotes arguments, not argv[0], for a terminated Windows parameter line.
/// This is CRT-compatible argument quoting, not cmd.exe or PowerShell source escaping.
pub fn command_line(
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> io::Result<Vec<u16>> {
    const LIMIT: usize = 32_767;
    let mut line = Vec::new();
    for argument in arguments {
        let value = wide_checked(argument)?;
        if value.len() > LIMIT {
            return Err(command_line_too_long());
        }
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(b'"' as u16);
        let mut slashes = 0;
        for &unit in &value[..value.len() - 1] {
            if unit == b'\\' as u16 {
                slashes += 1;
                continue;
            }
            let quoted = unit == b'"' as u16;
            line.extend(std::iter::repeat_n(
                b'\\' as u16,
                if quoted { slashes * 2 + 1 } else { slashes },
            ));
            slashes = 0;
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
        line.push(b'"' as u16);
        if line.len() >= LIMIT {
            return Err(command_line_too_long());
        }
    }
    line.push(0);
    Ok(line)
}

fn command_line_too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Windows arguments exceed the 32,767 UTF-16 command-line limit; the executable also needs space",
    )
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

    #[test]
    fn command_line_round_trip_keeps_native_arguments_and_delimiters() {
        let mut arguments: Vec<OsString> = [
            "",
            "plain",
            "two words",
            "\ttab\t",
            r"C:\",
            r"\\server\share\",
            r"\\?\C:\literal. \",
            "single'quote;literal",
            "left\"right",
        ]
        .map(OsString::from)
        .into();
        arguments.push(OsString::from_wide(&[
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0xd800,
            b'x' as u16,
        ]));
        arguments.push(OsString::from_wide(&[0xfffd, b'x' as u16]));
        for slashes in 0..=5 {
            for tail in ["", "\"", "\"quoted\"", "end\\"] {
                arguments.push(format!("prefix {}{tail}", "\\".repeat(slashes)).into());
            }
        }
        let encoded = command_line(&arguments).unwrap();
        assert_eq!(crate::testutil::parse_parameters(&encoded), arguments);
        assert!(
            crate::testutil::parse_parameters(&command_line(std::iter::empty::<&OsStr>()).unwrap())
                .is_empty()
        );
    }

    #[test]
    fn command_line_rejects_nul_and_unrepresentable_length() {
        assert_eq!(
            command_line([OsStr::new("safe\0different")])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            command_line(["x".repeat(32_767)]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            command_line(["\\".repeat(16_384)]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
