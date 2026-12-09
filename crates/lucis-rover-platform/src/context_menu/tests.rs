use super::*;
use crate::{fs::FileReference, testutil::Temp};
use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromIDList};

#[test]
fn menu_identifiers_keep_native_selection_backgrounds_and_display_aliases_separate() {
    let temp = Temp::new();
    let native = temp.0.join(OsString::from_wide(&[0xd800, b'x' as u16]));
    let alias = temp.0.join(OsString::from_wide(&[0xfffd, b'x' as u16]));
    fs::create_dir(&native).unwrap();
    fs::create_dir(&alias).unwrap();
    let paths = [native.join("one,quoted.txt"), alias.join("one,quoted.txt")];
    fs::write(&paths[0], b"native").unwrap();
    fs::write(&paths[1], b"alias").unwrap();
    let mut extended = OsString::from(r"\\?\");
    extended.push(native.as_os_str());
    let _apartment = Apartment::sta().unwrap();
    for target in [
        Target::Items(paths.to_vec()),
        Target::Background(native),
        Target::Background(PathBuf::from(extended)),
    ] {
        let expected = match &target {
            Target::Items(paths) => paths.as_slice(),
            Target::Background(path) => std::slice::from_ref(path),
        };
        let identifiers = prepare_ids(&target).unwrap();
        assert_eq!(identifiers.len(), expected.len());
        for (identifier, path) in identifiers.iter().zip(expected) {
            // SAFETY: The initialized thread retains the actual owned ID allocation.
            let item: IShellItem = unsafe { SHCreateItemFromIDList(identifier.as_ptr()) }.unwrap();
            let resolved = crate::testutil::shell_item_path(&item);
            assert_eq!(
                FileReference::open(&resolved).unwrap().identity(),
                FileReference::open(path).unwrap().identity(),
            );
        }
    }
    assert_eq!(fs::read(&paths[0]).unwrap(), b"native");
    assert_eq!(fs::read(&paths[1]).unwrap(), b"alias");
}

#[test]
fn menu_preparation_rejects_empty_nul_and_literal_parent_aliases() {
    let temp = Temp::new();
    let alias = temp.0.join("literal");
    let literal = temp.0.join("literal. ");
    fs::create_dir(&alias).unwrap();
    fs::create_dir(lucis_rover_core::path::os_path(&literal)).unwrap();
    fs::write(alias.join("file.txt"), b"alias").unwrap();
    fs::write(
        lucis_rover_core::path::os_path(&literal.join("file.txt")),
        b"selected",
    )
    .unwrap();
    let mut nul = alias.join("file.txt").into_os_string();
    nul.push("\0ignored");
    let _apartment = Apartment::sta().unwrap();
    assert!(prepare_ids(&Target::Items(Vec::new())).is_err());
    for path in [
        PathBuf::from(nul),
        literal.join("file.txt"),
        literal.clone(),
    ] {
        assert!(prepare_ids(&Target::Items(vec![path.clone()])).is_err());
        assert!(prepare_ids(&Target::Background(path)).is_err());
    }
    assert_eq!(fs::read(alias.join("file.txt")).unwrap(), b"alias");
    assert_eq!(
        fs::read(lucis_rover_core::path::os_path(&literal.join("file.txt"))).unwrap(),
        b"selected",
    );
}
