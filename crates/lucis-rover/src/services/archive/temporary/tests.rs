use super::*;
use crate::archive::{
    catalog,
    tests::{Temp, gzip, sample_tar},
};
use lucis_rover_ops::osfs;
use std::{
    cell::Cell,
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    time::{Duration, Instant},
};

fn prepared(temp: &Temp) -> ExtractedFile {
    let archive = temp.0.join("notes.txt.gz");
    fs::write(&archive, gzip(b"archive bytes")).unwrap();
    extract_one(&archive, "notes.txt", &temp.0, &|| true).unwrap()
}

#[test]
fn failed_handoffs_clean_owned_output_and_report_retained_foreign_children() {
    for foreign_child in [false, true] {
        let temp = Temp::new("archive-open-failed-handoff");
        let file = prepared(&temp);
        let path = file.path().to_path_buf();
        let root = path.parent().unwrap().to_path_buf();
        let foreign = root.join("foreign.txt");
        if foreign_child {
            fs::write(&foreign, b"foreign bytes").unwrap();
        }
        let error = file
            .open_with(|path| {
                assert_eq!(fs::read(path).unwrap(), b"archive bytes");
                Err("No application accepted the file.".into())
            })
            .unwrap_err();
        assert!(error.contains("No application accepted"));
        assert!(!path.exists());
        if foreign_child {
            assert!(error.contains("clean up temporary archive output"));
            assert_eq!(fs::read(foreign).unwrap(), b"foreign bytes");
        } else {
            assert!(!root.exists());
        }
    }
}

#[test]
fn replaced_files_and_roots_are_not_opened_or_removed() {
    for replace_root in [false, true] {
        let temp = Temp::new("archive-open-replacement");
        let archive = temp.0.join("sample.tar");
        fs::write(&archive, sample_tar()).unwrap();
        let moved = temp.0.join("moved");
        let root_replaced = Cell::new(false);
        let file = extract_one(&archive, "docs/readme.txt", &temp.0, &|| {
            if replace_root
                && !root_replaced.get()
                && let Some(root) = fs::read_dir(&temp.0).unwrap().find_map(|entry| {
                    let entry = entry.unwrap();
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("LucisRover-archive-")
                        .then(|| entry.path())
                })
            {
                fs::rename(&root, &moved).unwrap();
                fs::create_dir_all(root.join("docs")).unwrap();
                fs::write(root.join("docs").join("readme.txt"), b"foreign replacement").unwrap();
                root_replaced.set(true);
            }
            true
        })
        .unwrap();
        let path = file.path().to_path_buf();
        if replace_root {
            assert!(root_replaced.get());
        } else {
            fs::rename(&path, &moved).unwrap();
            fs::write(&path, b"foreign replacement").unwrap();
        }
        let called = Cell::new(false);
        let error = file
            .open_with(|_| {
                called.set(true);
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("confirm the temporary archive copy"));
        assert!(!called.get());
        assert_eq!(fs::read(&path).unwrap(), b"foreign replacement");
        assert!(!moved.exists());
    }
}

#[test]
fn accepted_handoffs_allow_edits_pin_names_and_retain_the_copy() {
    let temp = Temp::new("archive-open-accepted");
    let file = prepared(&temp);
    let path = file.path().to_path_buf();
    let root = path.parent().unwrap().to_path_buf();
    file.open_with(|path| {
        assert_eq!(fs::read(path).unwrap(), b"archive bytes");
        fs::write(path, b"external edits").unwrap();
        assert!(fs::rename(path, temp.0.join("renamed-file")).is_err());
        assert!(fs::rename(&root, temp.0.join("renamed-root")).is_err());
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"external edits");
    fs::rename(&path, temp.0.join("after-handoff")).unwrap();
}

#[test]
fn streaming_cancellation_and_panics_clean_actual_partial_output() {
    for panic in [false, true] {
        let temp = Temp::new("archive-open-cancel");
        let archive = temp.0.join("notes.txt.gz");
        fs::write(&archive, gzip(&vec![7; 2 << 20])).unwrap();
        let parent = temp.0.join("open");
        fs::create_dir(&parent).unwrap();
        let saw_partial = Cell::new(false);
        let started = Instant::now();
        let result = extract_one(&archive, "notes.txt", &parent, &|| {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "archive cancellation did not stop the copy loop"
            );
            let partial = fs::read_dir(&parent).unwrap().any(|entry| {
                fs::metadata(entry.unwrap().path().join("notes.txt"))
                    .is_ok_and(|metadata| metadata.len() > 0)
            });
            if partial {
                saw_partial.set(true);
                assert!(!panic, "owned extraction callback failure");
            }
            !partial
        });
        let error = result.unwrap_err();
        assert!(saw_partial.get());
        assert!(error.contains(if panic {
            "owned extraction callback failure"
        } else {
            "cancelled"
        }));
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    }
}

#[test]
fn launch_panics_retain_the_copy_and_report_unknown_effects() {
    let temp = Temp::new("archive-open-launch-panic");
    let file = prepared(&temp);
    let path = file.path().to_path_buf();
    let error = file
        .open_with(|path| {
            assert_eq!(fs::read(path).unwrap(), b"archive bytes");
            panic!("owned launch failure");
        })
        .unwrap_err();
    assert!(error.contains("owned launch failure"));
    assert!(error.contains("launch effects are unknown"));
    assert_eq!(fs::read(path).unwrap(), b"archive bytes");
}

#[test]
fn native_sources_and_temporary_parents_do_not_use_their_display_aliases() {
    let temp = Temp::new("archive-open-native");
    let archive = temp.0.join(OsString::from_wide(&[
        0xd800,
        b'.'.into(),
        b't'.into(),
        b'a'.into(),
        b'r'.into(),
    ]));
    let alias = temp.0.join("\u{fffd}.tar");
    osfs::write(&archive, sample_tar()).unwrap();
    fs::write(&alias, b"foreign alias archive").unwrap();
    let parent = temp
        .0
        .join(OsString::from_wide(&[0xd801, b'.'.into(), b' '.into()]));
    osfs::create_dir(&parent).unwrap();
    let alias_parent = temp.0.join("\u{fffd}");
    fs::create_dir(&alias_parent).unwrap();
    fs::write(alias_parent.join("foreign.txt"), b"foreign parent").unwrap();
    let file = extract_one(&archive, "docs/readme.txt", &parent, &|| true).unwrap();
    assert_eq!(osfs::read(file.path()).unwrap(), b"read me");
    file.open_with(|path| {
        assert_eq!(osfs::read(path).unwrap(), b"read me");
        Err("No external app was launched in the owned fixture.".into())
    })
    .unwrap_err();
    assert_eq!(osfs::read_dir(&parent).unwrap().count(), 0);
    assert_eq!(fs::read(alias).unwrap(), b"foreign alias archive");
    assert_eq!(fs::read_dir(&alias_parent).unwrap().count(), 1);
    assert_eq!(
        fs::read(alias_parent.join("foreign.txt")).unwrap(),
        b"foreign parent"
    );
}

#[test]
fn catalog_readers_hold_the_actual_archive_against_ordinary_writers() {
    let temp = Temp::new("archive-open-source-lease");
    let archive = temp.0.join("sample.tar");
    let bytes = sample_tar();
    fs::write(&archive, &bytes).unwrap();
    let checked = Cell::new(false);
    catalog(&archive, 10, &|| {
        checked.set(true);
        assert!(fs::OpenOptions::new().write(true).open(&archive).is_err());
        true
    })
    .unwrap();
    assert!(checked.get());
    assert_eq!(fs::read(&archive).unwrap(), bytes);
    fs::OpenOptions::new().write(true).open(&archive).unwrap();
}
