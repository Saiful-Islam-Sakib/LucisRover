use super::*;
use std::{
    ffi::OsString,
    io::Write,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-links-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn target(&self) -> PathBuf {
        let path = self.0.join(OsString::from_wide(&[0xd800]));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside"), b"target bytes").unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!(
                "Owned link fixture cleanup failed at {}: {error}",
                self.0.display()
            );
        }
    }
}

#[test]
fn hard_links_capture_the_source_object_and_never_replace_a_destination() {
    let temp = Temp::new();
    let source = temp.0.join("source");
    let other = temp.0.join("other");
    let link = temp.0.join("link");
    fs::write(&source, b"source bytes").unwrap();
    fs::write(&other, b"other bytes").unwrap();
    let expected = FileReference::open(&source).unwrap().identity();
    assert_eq!(create_hard_link(&source, &link).unwrap(), expected);
    assert_eq!(FileReference::open(&link).unwrap().identity(), expected);
    assert_eq!(fs::read(&link).unwrap(), b"source bytes");
    assert_eq!(
        create_hard_link(&other, &link).unwrap_err().error.kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&link).unwrap(), b"source bytes");
    fs::remove_file(&link).unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"source bytes");
}

#[test]
fn junctions_preserve_native_targets_and_restore_dangling_snapshots() {
    let temp = Temp::new();
    let target = temp.target();
    let link = temp.0.join("link");
    let identity = create_junction(&target, &link).unwrap();
    assert_eq!(fs::read(link.join("inside")).unwrap(), b"target bytes");
    let original = read_link(&link).unwrap();
    assert_eq!(original.kind(), LinkKind::Junction);
    let removed = remove_link(&link, identity).unwrap();
    assert_eq!(removed, original);
    assert!(!link.exists());
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"target bytes");
    fs::remove_file(target.join("inside")).unwrap();
    fs::remove_dir(&target).unwrap();
    let restored = restore_link(&link, &removed).unwrap();
    assert_eq!(FileReference::open(&link).unwrap().identity(), restored);
    assert_eq!(read_link(&link).unwrap(), original);
    remove_link(&link, restored).unwrap();
}

#[test]
fn copied_junction_cleanup_uses_the_copied_object_not_its_replacement_or_target() {
    let temp = Temp::new();
    let target = temp.target();
    let source = temp.0.join("source");
    let output = temp
        .0
        .join(OsString::from_wide(&[0xd801, b'.'.into(), b' '.into()]));
    let moved = temp
        .0
        .join(OsString::from_wide(&[0xd802, b'.'.into(), b' '.into()]));
    create_junction(&target, &source).unwrap();
    let receipt = copy_junction(&source, &output).unwrap();
    assert!(receipt.source.same_link_as(&receipt.destination).unwrap());
    fs::rename(os_path(&output), os_path(&moved)).unwrap();
    fs::create_dir(os_path(&output)).unwrap();
    fs::write(os_path(&output.join("foreign")), b"foreign bytes").unwrap();
    receipt.destination.discard().unwrap();
    drop(receipt);
    assert!(fs::symlink_metadata(os_path(&moved)).is_err());
    assert_eq!(
        fs::read(os_path(&output.join("foreign"))).unwrap(),
        b"foreign bytes"
    );
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"target bytes");
    assert_eq!(fs::read(source.join("inside")).unwrap(), b"target bytes");
}

#[test]
fn guarded_unlink_refuses_a_replacement_and_an_ordinary_directory() {
    let temp = Temp::new();
    let target = temp.target();
    let link = temp.0.join("link");
    let moved = temp.0.join("retained");
    let expected = create_junction(&target, &link).unwrap();
    fs::rename(&link, &moved).unwrap();
    fs::create_dir(&link).unwrap();
    fs::write(link.join("foreign"), b"foreign bytes").unwrap();
    assert!(remove_link(&link, expected).is_err());
    let ordinary = FileReference::open(&link).unwrap().identity();
    assert!(remove_link(&link, ordinary).is_err());
    assert_eq!(fs::read(link.join("foreign")).unwrap(), b"foreign bytes");
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"target bytes");
}

#[test]
fn failed_reparse_setup_preserves_foreign_children_and_reports_cleanup_uncertainty() {
    let temp = Temp::new();
    let target = temp.target();
    let source = temp.0.join("source");
    create_junction(&target, &source).unwrap();
    let snapshot = read_link(&source).unwrap();
    let output = temp.0.join("output");
    let created = CreatedEntry::create_reparse(&output, true).unwrap();
    let mut child = created
        .create_file_child(std::ffi::OsStr::new("foreign"))
        .unwrap();
    child.file_mut().write_all(b"foreign bytes").unwrap();
    drop(child);
    let error = complete_link(created, &output, &snapshot).unwrap_err();
    assert!(error.uncertain);
    assert!(error.to_string().contains("cleanup"));
    assert_eq!(fs::read(output.join("foreign")).unwrap(), b"foreign bytes");
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"target bytes");
}

#[test]
fn malformed_link_data_and_nul_aliases_fail_before_creation() {
    let temp = Temp::new();
    let target = temp.target();
    let link = temp.0.join("link");
    create_junction(&target, &link).unwrap();
    let original = read_link(&link).unwrap();
    for offset in [4, 8, 10] {
        let mut data = original.data().to_vec();
        data[offset] ^= 1;
        assert!(LinkSnapshot::new(true, data).is_err());
    }
    let alias = temp.0.join("nul-alias");
    let mut invalid = alias.as_os_str().to_os_string();
    invalid.push(OsString::from_wide(&[0, b'x'.into()]));
    assert_eq!(
        create_junction(&target, Path::new(&invalid))
            .unwrap_err()
            .error
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(fs::symlink_metadata(&alias).is_err());
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"target bytes");
}

fn symbolic_data(substitute: &str, print: &str, relative: bool) -> LinkSnapshot {
    let substitute: Vec<u16> = substitute.encode_utf16().collect();
    let print: Vec<u16> = print.encode_utf16().collect();
    let path_bytes = (substitute.len() + print.len()) * 2;
    let mut data = Vec::new();
    data.extend(super::super::links::SYMBOLIC.to_le_bytes());
    data.extend(((12 + path_bytes) as u16).to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(((substitute.len() * 2) as u16).to_le_bytes());
    data.extend(((substitute.len() * 2) as u16).to_le_bytes());
    data.extend(((print.len() * 2) as u16).to_le_bytes());
    data.extend(u32::from(relative).to_le_bytes());
    for unit in substitute.iter().chain(&print) {
        data.extend(unit.to_le_bytes());
    }
    LinkSnapshot::new(false, data).unwrap()
}

#[test]
fn symbolic_targets_rebuild_from_print_or_substitute_names() {
    let target = |data: LinkSnapshot| data.symbolic_target().unwrap();
    assert_eq!(target(symbolic_data(r"\??\C:\x", r"C:\x", false)), r"C:\x");
    assert_eq!(target(symbolic_data("t.txt", "t.txt", true)), "t.txt");
    assert_eq!(target(symbolic_data(r"\??\C:\y", "", false)), r"C:\y");
    assert_eq!(
        target(symbolic_data(r"\??\UNC\server\share", "", false)),
        r"\\server\share"
    );
}

fn staging_leftovers(dir: &Path) -> Vec<OsString> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(".lucis-link-"))
        .collect()
}

/// Runs everywhere: without the privilege it proves failure leaves no staging/link entries;
/// with Developer Mode or the privilege it exercises owned creation, Undo and Redo.
#[test]
fn symbolic_links_are_producer_owned_or_fail_without_leftovers() {
    let temp = Temp::new();
    let target = temp.0.join("target.txt");
    fs::write(&target, b"target bytes").unwrap();
    let link = temp.0.join(OsString::from_wide(&[b'l'.into(), 0xd800]));
    let created = match create_symbolic_link(&target, &link, false) {
        Err(error) if error.error.kind() == io::ErrorKind::PermissionDenied => {
            assert!(!error.uncertain);
            assert!(error.error.to_string().contains("Developer Mode"));
            assert!(fs::symlink_metadata(&link).is_err());
            assert!(staging_leftovers(&temp.0).is_empty());
            eprintln!(
                "skipped owned symbolic round trip: this account can't create symbolic links"
            );
            return;
        }
        result => result.unwrap(),
    };
    assert!(staging_leftovers(&temp.0).is_empty());
    assert_eq!(FileReference::open(&link).unwrap().identity(), created);
    assert_eq!(link_kind(&link).unwrap(), LinkKind::Symbolic);
    assert_eq!(fs::read(&link).unwrap(), b"target bytes");

    let occupied = temp.0.join("occupied");
    fs::write(&occupied, b"keep").unwrap();
    let refused = create_symbolic_link(&target, &occupied, false).unwrap_err();
    assert!(!refused.uncertain);
    assert_eq!(fs::read(&occupied).unwrap(), b"keep");
    assert!(staging_leftovers(&temp.0).is_empty());

    let copy = temp.0.join("copy");
    let receipt = copy_link(&link, &copy).unwrap();
    assert!(
        receipt
            .source
            .same_link_as(&FileReference::open(&copy).unwrap())
            .unwrap()
    );
    // The receipt's source handle allows deletion but, like any open handle, keeps a removed
    // name in the directory until it closes. Release it before the Undo round trip.
    drop(receipt);

    let removed = remove_link(&link, created).unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
    let restored = restore_link(&link, &removed).unwrap();
    assert_eq!(FileReference::open(&link).unwrap().identity(), restored);
    assert_eq!(read_link(&link).unwrap(), removed);
    assert!(staging_leftovers(&temp.0).is_empty());
}
