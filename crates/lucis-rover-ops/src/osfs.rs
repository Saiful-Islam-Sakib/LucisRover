//! Compatibility facade for the shared native-aware filesystem policy.

pub use lucis_rover_platform::fs::osfs::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::path::PathBuf;

    #[cfg(windows)]
    #[test]
    fn plain_paths_preserve_non_unicode_drive_and_unc_names() {
        use std::{
            ffi::OsString,
            os::windows::ffi::{OsStrExt, OsStringExt},
        };
        for (extended, normal) in [
            (r"\\?\C:\folder\", r"C:\folder\"),
            (r"\\?\UNC\server\share\", r"\\server\share\"),
        ] {
            let suffix = [0xd800, b'x' as u16];
            let encoded: Vec<_> = extended.encode_utf16().chain(suffix).collect();
            let path = PathBuf::from(OsString::from_wide(&encoded));
            let expected: Vec<_> = normal.encode_utf16().chain(suffix).collect();
            assert_eq!(
                plain(path).as_os_str().encode_wide().collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn special_non_unicode_files_cannot_overwrite_their_lossy_display_aliases() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let temp = crate::testutil::TempDir::new("raw-path");
        let units = [0xd800, b'x' as u16, b'.' as u16];
        let requested = temp.path().join(OsString::from_wide(&units));
        let alias = temp.path().join(String::from_utf16_lossy(&units));
        write(&alias, b"keep alias").unwrap();
        write(&requested, b"native name").unwrap();
        assert_eq!(
            read(&alias).unwrap(),
            b"keep alias",
            "a lossy path overwrote a different file"
        );
        assert_eq!(read(&requested).unwrap(), b"native name");
        let entries: Vec<_> = read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert!(entries.contains(&requested) && entries.contains(&alias));
    }

    #[test]
    fn bounded_reads_do_not_trust_a_files_earlier_size() {
        use std::io::Seek;
        let temp = crate::testutil::TempDir::new("bounded-read");
        let path = temp.path().join("growing");
        write(&path, b"1234").unwrap();
        let mut file = open(&path).unwrap();
        let earlier_size = file.metadata().unwrap().len();
        assert_eq!(read_bounded(&mut file, earlier_size).unwrap(), b"1234");
        file.rewind().unwrap();
        write(&path, b"123456789abcdef").unwrap();
        assert_eq!(read_bounded(&mut file, earlier_size).unwrap(), b"12345");
    }

    #[cfg(windows)]
    #[test]
    fn handles_device_names_trailing_dots_and_long_paths() {
        let t = crate::testutil::TempDir::new("osfs");
        let con = t.path().join("CON");
        create_dir(&con).unwrap();
        let nul = con.join("nul.txt");
        create(&nul).unwrap();
        let dot = t.path().join("dot.");
        rename(&nul, &dot).unwrap();
        assert!(exists(&dot) && !exists(&nul));
        let names: Vec<_> = read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert!(names.contains(&dot) && names.contains(&con));
        let mut deep = t.path().to_path_buf();
        for _ in 0..12 {
            deep.push("a_rather_long_folder_name_to_pass_the_limit");
        }
        create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 300 && metadata(&deep).unwrap().is_dir());
        crate::platform::remove_all(t.path()).unwrap();
    }
}
