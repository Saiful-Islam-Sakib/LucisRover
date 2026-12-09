use super::*;
use crate::testutil::parse_parameters;
use std::{ffi::OsString, os::windows::ffi::OsStringExt};

#[test]
fn elevated_parameters_keep_drive_and_share_roots() {
    for folder in [r"C:\", r"\\server\share\", r"\\?\C:\"] {
        let folder = Path::new(folder);
        let encoded = elevation_parameters(Some(folder)).unwrap();
        assert_eq!(parse_parameters(&encoded), [folder.as_os_str().to_owned()]);
    }
    assert!(parse_parameters(&elevation_parameters(None).unwrap()).is_empty());
}

#[test]
fn elevated_parameters_keep_native_folder_instead_of_display_alias() {
    let mut folder = OsString::from(r"C:\native ");
    folder.push(OsString::from_wide(&[0xd800, b'x' as u16]));
    folder.push(r". \");
    let encoded = elevation_parameters(Some(Path::new(&folder))).unwrap();
    assert_eq!(parse_parameters(&encoded), [folder]);
}

#[test]
fn elevated_parameters_reject_nul_before_dispatch() {
    assert_eq!(
        elevation_parameters(Some(Path::new("C:\\safe\0different")))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
}
