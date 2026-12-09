use super::*;
use crate::{com::Apartment, testutil::Temp};
use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt};
use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;

fn resolved(items: &DragItems, index: u32) -> PathBuf {
    // SAFETY: The filesystem array/interface is owned on this initialized thread.
    // GetDisplayName transfers a terminated task allocation, copied before its exact free.
    let units = unsafe {
        let item = items.items.GetItemAt(index).unwrap();
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).unwrap();
        let units = name.as_wide().to_vec();
        CoTaskMemFree(Some(name.0.cast()));
        units
    };
    PathBuf::from(OsString::from_wide(&units))
}

#[test]
fn nul_drag_path_cannot_prepare_the_truncated_alias() {
    let _apartment = Apartment::sta().unwrap();
    let temp = Temp::new();
    let alias = temp.0.join("alias.txt");
    fs::write(&alias, b"Alias must not become an outgoing drag.").unwrap();
    let mut invalid = alias.as_os_str().to_os_string();
    invalid.push("\0ignored");
    let result = prepare_items(&[PathBuf::from(invalid)]);
    let actual = result.as_ref().ok().map(|items| resolved(items, 0));
    assert!(result.is_err(), "NUL input resolved to {actual:?}");
    assert_eq!(
        fs::read(&alias).unwrap(),
        b"Alias must not become an outgoing drag."
    );
}

#[test]
fn literal_parent_drag_path_cannot_prepare_a_trimmed_alias() {
    let _apartment = Apartment::sta().unwrap();
    let temp = Temp::new();
    let literal = temp.0.join("literal. ");
    let alias = temp.0.join("literal");
    fs::create_dir(lucis_rover_core::path::os_path(&literal)).unwrap();
    fs::create_dir(&alias).unwrap();
    let selected = literal.join("sample.txt");
    fs::write(lucis_rover_core::path::os_path(&selected), b"selected").unwrap();
    fs::write(alias.join("sample.txt"), b"alias").unwrap();
    let result = prepare_items(&[selected]);
    let actual = result.as_ref().ok().map(|items| resolved(items, 0));
    assert!(result.is_err(), "Literal path was delegated as {actual:?}");
    assert_eq!(fs::read(alias.join("sample.txt")).unwrap(), b"alias");
    assert_eq!(
        fs::read(lucis_rover_core::path::os_path(&literal.join("sample.txt"))).unwrap(),
        b"selected"
    );
}

#[test]
fn ordinary_extended_and_native_drag_targets_keep_the_selected_file_identities() {
    use crate::fs::FileReference;

    let _apartment = Apartment::sta().unwrap();
    let temp = Temp::new();
    let ordinary = temp.0.join("ordinary.txt");
    let native = temp.0.join(OsString::from_wide(&[0xd800, b'x' as u16]));
    let display = temp.0.join(OsString::from_wide(&[0xfffd, b'x' as u16]));
    for (path, content) in [
        (&ordinary, &b"ordinary"[..]),
        (&native, &b"native"[..]),
        (&display, &b"display alias"[..]),
    ] {
        fs::write(lucis_rover_core::path::os_path(path), content).unwrap();
    }
    let mut extended = OsString::from(r"\\?\");
    extended.push(ordinary.as_os_str());
    let paths = [
        ordinary,
        PathBuf::from(extended),
        native.clone(),
        display.clone(),
    ];
    let prepared = prepare_items(&paths).unwrap();
    // SAFETY: The array remains owned on the initialized caller thread.
    let count = unsafe { prepared.items.GetCount() }.unwrap();
    assert_eq!(count, paths.len() as u32);
    for (index, path) in paths.iter().enumerate() {
        let actual = resolved(&prepared, index as u32);
        assert_eq!(
            FileReference::open(&actual).unwrap().identity(),
            FileReference::open(path).unwrap().identity()
        );
    }
    assert_eq!(
        fs::read(lucis_rover_core::path::os_path(&native)).unwrap(),
        b"native"
    );
    assert_eq!(fs::read(&display).unwrap(), b"display alias");
}
