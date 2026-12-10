use super::*;
use super::{
    artifacts::{MAX_FILE, RECEIPTS, State},
    publication::publish_using,
};
use lucis_rover_platform::fs::{FileReference, os_path};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::windows::ffi::OsStringExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const APP: &str = "LucisRover.exe";

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let id = lucis_rover_platform::random::bytes::<16>().unwrap();
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let root = std::env::temp_dir().join(format!("lucis-update-artifacts-{id}"));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("app")).unwrap();
        Self(root)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(os_path(&self.0)) {
            if thread::panicking() {
                eprintln!(
                    "Owned update fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            } else {
                panic!(
                    "Owned update fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        } else {
            assert!(fs::symlink_metadata(os_path(&self.0)).is_err());
        }
    }
}

fn package(entries: &[(&str, &[u8])]) -> Vec<u8> {
    package_with_lifecycle(entries, Some(LIFECYCLE_DOCUMENT))
}

fn package_with_lifecycle(entries: &[(&str, &[u8])], document: Option<&[u8]>) -> Vec<u8> {
    let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(
            *name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    if let Some(document) = document {
        zip.start_file(
            LIFECYCLE_FILE,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(document).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn ordinary() -> Vec<u8> {
    package(&[
        (APP, b"owned application"),
        ("sub/helper.exe", b"owned helper"),
    ])
}

#[test]
fn startup_health_preserves_legacy_empty_markers_without_writing() {
    let temp = Temp::new();
    let version = temp.0.join("app").join("1.0");
    fs::create_dir(&version).unwrap();
    assert!(!startup_acknowledged(&temp.0, "1.0").unwrap());
    let marker = version.join(".started-ok");
    fs::write(&marker, b"").unwrap();
    let reader = FileReference::open_snapshot(&marker).unwrap();
    let identity = reader.identity();
    acknowledge_startup(&temp.0, "1.0").unwrap();
    assert!(startup_acknowledged(&temp.0, "1.0").unwrap());
    assert_eq!(FileReference::open(&marker).unwrap().identity(), identity);
    drop(reader);
    fs::remove_file(&marker).unwrap();
    acknowledge_startup(&temp.0, "1.0").unwrap();
    assert!(startup_acknowledged(&temp.0, "1.0").unwrap());
    assert!(fs::read(&marker).unwrap().is_empty());
}

#[test]
fn startup_health_rejects_reparse_markers_roots_and_invalid_versions() {
    use lucis_rover_platform::fs::links::{create_junction, remove_link};

    let temp = Temp::new();
    let version = temp.0.join("app").join("1.0");
    let foreign = temp.0.join("foreign");
    fs::create_dir(&version).unwrap();
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("proof"), b"foreign contents").unwrap();
    let marker = version.join(".started-ok");
    let identity = create_junction(&foreign, &marker).unwrap();
    assert!(startup_acknowledged(&temp.0, "1.0").is_err());
    assert!(acknowledge_startup(&temp.0, "1.0").is_err());
    remove_link(&marker, identity).unwrap();
    fs::rename(&version, temp.0.join("original-version")).unwrap();
    create_junction(&foreign, &version).unwrap();
    assert!(startup_acknowledged(&temp.0, "1.0").is_err());
    assert!(acknowledge_startup(&temp.0, "1.0").is_err());
    assert_eq!(
        fs::read(foreign.join("proof")).unwrap(),
        b"foreign contents"
    );
    assert!(!foreign.join(".started-ok").exists());
    for version in ["..", "1.0\\child", "1.0\0"] {
        assert!(startup_acknowledged(&temp.0, version).is_err());
        assert!(acknowledge_startup(&temp.0, version).is_err());
    }
}

#[test]
fn startup_health_concurrent_windows_share_one_empty_acknowledgment() {
    use std::sync::{Arc, Barrier};

    let temp = Temp::new();
    fs::create_dir(temp.0.join("app").join("1.0")).unwrap();
    let barrier = Arc::new(Barrier::new(8));
    let results = thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let barrier = barrier.clone();
                let root = &temp.0;
                scope.spawn(move || {
                    barrier.wait();
                    acknowledge_startup(root, "1.0")
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    for result in results {
        assert!(result.is_ok(), "{result:?}");
    }
    assert!(startup_acknowledged(&temp.0, "1.0").unwrap());
}

fn receipts(root: &Path) -> State {
    serde_json::from_slice(&fs::read(os_path(&root.join(RECEIPTS))).unwrap()).unwrap()
}

#[test]
fn publication_retains_native_roots_and_exact_created_files() {
    let temp = Temp::new();
    let native = OsString::from_wide(&[0xd800, b'r' as u16, b'.' as u16, b' ' as u16]);
    let root = temp.0.join(&native);
    fs::create_dir(os_path(&root)).unwrap();
    fs::create_dir(os_path(&root.join("app"))).unwrap();
    let alias = temp.0.join(native.to_string_lossy().as_ref());
    fs::create_dir(os_path(&alias)).unwrap();
    fs::write(os_path(&alias.join("proof")), b"display alias").unwrap();
    publish_package(&root, "1.0", &ordinary(), APP).unwrap();
    let version = root.join("app").join("1.0");
    assert_eq!(
        fs::read(os_path(&version.join(APP))).unwrap(),
        b"owned application"
    );
    assert_eq!(
        fs::read(os_path(&version.join("sub").join("helper.exe"))).unwrap(),
        b"owned helper"
    );
    let state = receipts(&root);
    assert_eq!(state.receipts.len(), 1);
    let receipt = &state.receipts[0];
    assert!(receipt.ready && receipt.published);
    assert_eq!(
        FileReference::open(&version).unwrap().identity(),
        receipt.directory
    );
    for entry in &receipt.entries {
        assert_eq!(
            FileReference::open(&version.join(&entry.path))
                .unwrap()
                .identity(),
            entry.identity
        );
    }
    let cleaned = cleanup(&root, &["1.0".to_owned()]).unwrap();
    assert_eq!(cleaned.removed, ["1.0"]);
    assert!(
        cleaned
            .notes
            .iter()
            .any(|note| note.contains("lifecycle marker"))
    );
    assert!(!os_path(&version.join(APP)).exists());
    assert_eq!(
        fs::read(os_path(&version.join(LIFECYCLE_FILE))).unwrap(),
        lifecycle::RETIRED_DOCUMENT
    );
    assert_eq!(
        fs::read(os_path(&alias.join("proof"))).unwrap(),
        b"display alias"
    );
}

#[test]
fn publication_uses_the_creator_root_not_a_replacement_staging_path() {
    let temp = Temp::new();
    let moved = temp.0.join("app").join("moved-owned-stage");
    let mut replaced = None;
    publish_using(&temp.0, "1.0", &ordinary(), APP, |stage| {
        fs::rename(stage, &moved).unwrap();
        fs::create_dir(stage).unwrap();
        fs::write(stage.join(APP), b"foreign staging occupant").unwrap();
        replaced = Some(stage.to_owned());
    })
    .unwrap();
    assert!(!moved.exists());
    assert_eq!(
        fs::read(temp.0.join("app").join("1.0").join(APP)).unwrap(),
        b"owned application"
    );
    let replaced = replaced.unwrap();
    assert_eq!(
        fs::read(replaced.join(APP)).unwrap(),
        b"foreign staging occupant"
    );
    cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert_eq!(
        fs::read(replaced.join(APP)).unwrap(),
        b"foreign staging occupant"
    );
}

#[test]
fn existing_versions_and_untracked_cleanup_names_are_never_adopted() {
    let temp = Temp::new();
    let version = temp.0.join("app").join("1.0");
    fs::create_dir(&version).unwrap();
    fs::write(version.join(APP), b"existing app").unwrap();
    let legacy = temp.0.join("app").join("2.0.partial");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("proof"), b"foreign partial").unwrap();
    let downloads = temp.0.join("downloads");
    fs::create_dir(&downloads).unwrap();
    fs::write(downloads.join("lucis-rover-1.0.zip"), b"foreign download").unwrap();
    assert_eq!(
        publish_package(&temp.0, "1.0", &ordinary(), APP)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(!temp.0.join(RECEIPTS).exists());
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert!(
        cleaned
            .notes
            .iter()
            .any(|note| note.contains("no producer receipt"))
    );
    assert_eq!(fs::read(version.join(APP)).unwrap(), b"existing app");
    assert_eq!(fs::read(legacy.join("proof")).unwrap(), b"foreign partial");
    assert_eq!(
        fs::read(downloads.join("lucis-rover-1.0.zip")).unwrap(),
        b"foreign download"
    );
    assert!(!temp.0.join(RECEIPTS).exists());
}

#[test]
fn a_racing_destination_is_kept_and_only_the_owned_stage_is_cleaned() {
    let temp = Temp::new();
    let destination = temp.0.join("app").join("1.0");
    let error = publish_using(&temp.0, "1.0", &ordinary(), APP, |_| {
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join(APP), b"racing version").unwrap();
    })
    .unwrap_err();
    assert!(error.to_string().contains("Couldn't publish"), "{error}");
    assert_eq!(fs::read(destination.join(APP)).unwrap(), b"racing version");
    assert_eq!(fs::read_dir(temp.0.join("app")).unwrap().count(), 1);
    assert!(receipts(&temp.0).receipts.is_empty());
}

#[test]
fn cleanup_never_follows_a_replacement_parent_or_adopts_a_replaced_version() {
    let temp = Temp::new();
    for version in ["1.0", "2.0"] {
        publish_package(&temp.0, version, &ordinary(), APP).unwrap();
    }
    let version = temp.0.join("app").join("1.0");
    let target = temp.0.join("foreign-target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("helper.exe"), b"foreign target").unwrap();
    fs::rename(version.join("sub"), version.join("retained-sub")).unwrap();
    lucis_rover_platform::fs::links::create_junction(&target, &version.join("sub")).unwrap();
    let moved = temp.0.join("app").join("moved-version");
    let replaced = temp.0.join("app").join("2.0");
    fs::rename(&replaced, &moved).unwrap();
    fs::create_dir(&replaced).unwrap();
    fs::write(replaced.join(APP), b"foreign version").unwrap();
    let cleaned = cleanup(&temp.0, &["1.0".to_owned(), "2.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert!(!cleaned.notes.is_empty());
    assert_eq!(
        fs::read(target.join("helper.exe")).unwrap(),
        b"foreign target"
    );
    assert_eq!(
        fs::read(version.join("retained-sub").join("helper.exe")).unwrap(),
        b"owned helper"
    );
    assert_eq!(fs::read(replaced.join(APP)).unwrap(), b"foreign version");
    assert_eq!(fs::read(moved.join(APP)).unwrap(), b"owned application");
}

#[test]
fn cleanup_preserves_replaced_modified_and_foreign_children() {
    let temp = Temp::new();
    publish_package(
        &temp.0,
        "1.0",
        &package(&[
            (APP, b"owned"),
            ("sub/edited", b"before"),
            ("sub/removable", b"owned too"),
        ]),
        APP,
    )
    .unwrap();
    let version = temp.0.join("app").join("1.0");
    fs::rename(version.join(APP), version.join("moved-original")).unwrap();
    fs::write(version.join(APP), b"foreign replacement").unwrap();
    fs::write(version.join("sub").join("edited"), b"user modification").unwrap();
    fs::write(version.join("sub").join("foreign"), b"foreign nested").unwrap();
    fs::write(version.join("foreign"), b"foreign root").unwrap();
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert!(cleaned.notes.iter().any(|note| note.contains("replaced")));
    assert_eq!(
        fs::read(version.join("sub").join("removable")).unwrap(),
        b"owned too"
    );
    assert_eq!(fs::read(version.join(APP)).unwrap(), b"foreign replacement");
    assert_eq!(fs::read(version.join("moved-original")).unwrap(), b"owned");
    assert_eq!(
        fs::read(version.join("sub").join("edited")).unwrap(),
        b"user modification"
    );
    assert_eq!(
        fs::read(version.join("sub").join("foreign")).unwrap(),
        b"foreign nested"
    );
    assert_eq!(fs::read(version.join("foreign")).unwrap(), b"foreign root");
    fs::remove_file(version.join(APP)).unwrap();
    fs::rename(version.join("moved-original"), version.join(APP)).unwrap();
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.notes.iter().any(|note| note.contains("modified")));
    assert!(!version.join("sub").join("removable").exists());
    assert!(!version.join(APP).exists());
    cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert_eq!(
        fs::read(version.join("sub").join("edited")).unwrap(),
        b"user modification"
    );
}

#[test]
fn interrupted_staging_keeps_receipts_and_untracked_bytes_across_restart() {
    let temp = Temp::new();
    let mut stage = None;
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            publish_using(&temp.0, "1.0", &ordinary(), APP, |path| {
                fs::write(path.join("foreign"), b"keep after interruption").unwrap();
                stage = Some(path.to_owned());
                panic!("owned injected interruption");
            })
        }))
        .is_err()
    );
    let stage = stage.unwrap();
    assert!(!receipts(&temp.0).receipts[0].published);
    let cleaned = cleanup(&temp.0, &[]).unwrap();
    assert!(!cleaned.notes.is_empty());
    assert!(!stage.join(APP).exists());
    assert!(!stage.join("sub").exists());
    assert_eq!(
        fs::read(stage.join("foreign")).unwrap(),
        b"keep after interruption"
    );
    assert!(receipts(&temp.0).receipts.is_empty());
    cleanup(&temp.0, &[]).unwrap();
    assert_eq!(
        fs::read(stage.join("foreign")).unwrap(),
        b"keep after interruption"
    );
}

#[test]
fn post_publication_acknowledgment_loss_does_not_clean_a_completed_version() {
    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let mut state = receipts(&temp.0);
    state.receipts[0].published = false;
    fs::write(temp.0.join(RECEIPTS), serde_json::to_vec(&state).unwrap()).unwrap();
    cleanup(&temp.0, &[]).unwrap();
    assert_eq!(receipts(&temp.0).receipts.len(), 1);
    assert_eq!(
        fs::read(temp.0.join("app").join("1.0").join(APP)).unwrap(),
        b"owned application"
    );
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert_eq!(cleaned.removed, ["1.0"]);
    assert!(receipts(&temp.0).receipts.is_empty());
}

#[test]
fn changed_children_or_receipt_inputs_block_handoff_without_data_rollback() {
    let temp = Temp::new();
    let error = publish_using(&temp.0, "1.0", &ordinary(), APP, |stage| {
        fs::rename(stage.join(APP), stage.join("original-app")).unwrap();
        fs::write(stage.join(APP), b"foreign handoff").unwrap();
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("changed before handoff"),
        "{error}"
    );
    let version = temp.0.join("app").join("1.0");
    assert_eq!(fs::read(version.join(APP)).unwrap(), b"foreign handoff");
    assert_eq!(
        fs::read(version.join("original-app")).unwrap(),
        b"owned application"
    );
    let bytes = br#"{"version":99,"receipts":[]}"#;
    let error = publish_using(&temp.0, "2.0", &ordinary(), APP, |_| {
        fs::write(temp.0.join(RECEIPTS), bytes).unwrap();
    })
    .unwrap_err();
    assert!(error.to_string().contains("was published"), "{error}");
    assert_eq!(fs::read(temp.0.join(RECEIPTS)).unwrap(), bytes);
    assert_eq!(
        fs::read(temp.0.join("app").join("2.0").join(APP)).unwrap(),
        b"owned application"
    );
    assert!(cleanup(&temp.0, &[]).is_err());
    assert_eq!(fs::read(version.join(APP)).unwrap(), b"foreign handoff");
}

#[test]
fn invalid_package_or_metadata_and_corrupt_payload_preserve_existing_inputs() {
    let temp = Temp::new();
    for bad in [
        package(&[("../escape", b"bad"), (APP, b"app")]),
        package(&[("C:stream", b"bad"), (APP, b"app")]),
        package(&[("only-helper", b"no app")]),
    ] {
        assert!(publish_package(&temp.0, "1.0", &bad, APP).is_err());
        assert_eq!(fs::read_dir(temp.0.join("app")).unwrap().count(), 0);
        assert!(!temp.0.join(RECEIPTS).exists());
    }
    let mut oversized = ordinary();
    let central = oversized
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    oversized[central + 24..central + 28].copy_from_slice(&((MAX_FILE + 1) as u32).to_le_bytes());
    assert!(publish_package(&temp.0, "1.0", &oversized, APP).is_err());
    assert_eq!(fs::read_dir(temp.0.join("app")).unwrap().count(), 0);
    let mut corrupt = ordinary();
    let body = corrupt
        .windows(b"owned application".len())
        .position(|bytes| bytes == b"owned application")
        .unwrap();
    corrupt[body] ^= 1;
    assert!(publish_package(&temp.0, "1.0", &corrupt, APP).is_err());
    assert_eq!(fs::read_dir(temp.0.join("app")).unwrap().count(), 0);
    assert!(receipts(&temp.0).receipts.is_empty());
    let original = b"{broken receipt";
    fs::write(temp.0.join(RECEIPTS), original).unwrap();
    assert!(publish_package(&temp.0, "1.0", &ordinary(), APP).is_err());
    assert!(cleanup(&temp.0, &[]).is_err());
    assert_eq!(fs::read(temp.0.join(RECEIPTS)).unwrap(), original);
    assert_eq!(fs::read_dir(temp.0.join("app")).unwrap().count(), 0);
}

#[test]
fn publication_and_cleanup_wait_for_the_actual_cooperating_writer() {
    let temp = Temp::new();
    let root = temp.0.clone();
    let (arrived, wait) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let publish = thread::spawn(move || {
        publish_using(&root, "1.0", &ordinary(), APP, |_| {
            arrived.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
        })
    });
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let root = temp.0.clone();
    let (finished, result) = mpsc::channel();
    let clean = thread::spawn(move || {
        finished.send(cleanup(&root, &[])).unwrap();
    });
    assert!(result.recv_timeout(Duration::from_millis(100)).is_err());
    release.send(()).unwrap();
    let published = publish.join().unwrap();
    let cleaned = result.recv_timeout(Duration::from_secs(5));
    clean.join().unwrap();
    published.unwrap();
    let cleaned = cleaned.unwrap().unwrap();
    assert!(cleaned.removed.is_empty());
    assert_eq!(
        fs::read(temp.0.join("app").join("1.0").join(APP)).unwrap(),
        b"owned application"
    );
}

#[test]
fn all_live_windows_exclude_retirement_before_any_helper_is_removed() {
    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let first = use_version(&temp.0, "1.0").unwrap();
    let second = use_version(&temp.0, "1.0").unwrap();
    let version = temp.0.join("app").join("1.0");
    let versions = ["1.0".to_owned()];
    let assert_kept = || {
        let cleaned = cleanup(&temp.0, &versions).unwrap();
        assert!(cleaned.removed.is_empty());
        assert!(cleaned.notes.iter().any(|note| note.contains("in use")));
        assert_eq!(fs::read(version.join(APP)).unwrap(), b"owned application");
        assert_eq!(
            fs::read(version.join("sub").join("helper.exe")).unwrap(),
            b"owned helper"
        );
    };
    assert_kept();
    drop(first);
    assert_kept();
    drop(second);
    assert_eq!(cleanup(&temp.0, &versions).unwrap().removed, ["1.0"]);
}

#[test]
fn retirement_rejects_new_startup_and_changed_resource_identity_or_bytes() {
    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let receipt = receipts(&temp.0).receipts[0].clone();
    let exclusive = lifecycle::exclusive(&temp.0, &receipt).unwrap();
    assert!(use_version(&temp.0, "1.0").is_err());
    drop(exclusive);
    let resource = temp.0.join("app").join("1.0").join(LIFECYCLE_FILE);
    fs::write(&resource, b"foreign resource").unwrap();
    assert!(use_version(&temp.0, "1.0").is_err());
    assert!(
        cleanup(&temp.0, &["1.0".to_owned()])
            .unwrap()
            .removed
            .is_empty()
    );
    assert_eq!(fs::read(&resource).unwrap(), b"foreign resource");
    fs::rename(&resource, temp.0.join("retained-resource")).unwrap();
    fs::write(&resource, LIFECYCLE_DOCUMENT).unwrap();
    let reader = use_version(&temp.0, "1.0").unwrap();
    drop(reader);
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert!(cleaned.notes.iter().any(|note| note.contains("replaced")));
    assert_eq!(
        fs::read(
            temp.0
                .join("app")
                .join("1.0")
                .join("sub")
                .join("helper.exe")
        )
        .unwrap(),
        b"owned helper"
    );
}

#[test]
fn legacy_packages_are_not_assumed_to_have_a_live_use_protocol() {
    let temp = Temp::new();
    let legacy = package_with_lifecycle(&[(APP, b"legacy app")], None);
    publish_package(&temp.0, "1.0", &legacy, APP).unwrap();
    assert!(receipts(&temp.0).receipts[0].usage.is_none());
    assert!(for_launch(&temp.0, "1.0").unwrap().is_none());
    assert!(use_version(&temp.0, "1.0").is_err());
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert!(
        cleaned
            .notes
            .iter()
            .any(|note| note.contains("no verified live-use"))
    );
    assert_eq!(
        fs::read(temp.0.join("app").join("1.0").join(APP)).unwrap(),
        b"legacy app"
    );
    let future = package_with_lifecycle(&[(APP, b"future app")], Some(b"future protocol"));
    assert!(publish_package(&temp.0, "2.0", &future, APP).is_err());
    assert!(!temp.0.join("app").join("2.0").exists());
}

#[test]
fn another_owned_process_keeps_its_version_whole_until_actual_exit() {
    use lucis_rover_platform::process::RunningProcess;
    use std::process::Command;

    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "updates::tests::owned_usage_child",
        "--ignored",
        "--nocapture",
    ]);
    command
        .env("LUCIS_ROVER_USAGE_TEST_ROOT", &temp.0)
        .env("LUCIS_ROVER_USAGE_TEST_MODE", "direct");
    let mut child = RunningProcess::start(&mut command, 4096).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !temp.0.join("usage-ready").exists() {
        assert!(
            Instant::now() < deadline,
            "owned child did not acquire its lease"
        );
        assert!(
            child.poll().unwrap().is_none(),
            "{:?}",
            String::from_utf8_lossy(child.recent_stderr())
        );
        thread::sleep(Duration::from_millis(10));
    }
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert_eq!(
        fs::read(
            temp.0
                .join("app")
                .join("1.0")
                .join("sub")
                .join("helper.exe")
        )
        .unwrap(),
        b"owned helper"
    );
    fs::write(temp.0.join("usage-release"), b"release").unwrap();
    let status = loop {
        if let Some(status) = child.poll().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "owned child did not exit");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(
        status.success(),
        "{:?}",
        String::from_utf8_lossy(child.recent_stderr())
    );
    assert_eq!(
        cleanup(&temp.0, &["1.0".to_owned()]).unwrap().removed,
        ["1.0"]
    );
}

#[test]
#[ignore = "supervised owned child entrypoint; invoked by the parent lease regression"]
fn owned_usage_child() {
    use std::process::{Command, Stdio};

    let root =
        PathBuf::from(std::env::var_os("LUCIS_ROVER_USAGE_TEST_ROOT").expect("owned child root"));
    let mode = std::env::var("LUCIS_ROVER_USAGE_TEST_MODE").expect("owned child mode");
    let _usage = match mode.as_str() {
        "launcher" => {
            let usage = use_version(&root, "1.0").unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "updates::tests::owned_usage_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("LUCIS_ROVER_USAGE_TEST_MODE", "retained")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            drop(usage.start(&mut command).unwrap());
            return;
        }
        "direct" => Some(use_version(&root, "1.0").unwrap()),
        "retained" => None,
        _ => panic!("unsupported owned child mode"),
    };
    fs::write(root.join("usage-ready"), b"ready").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !root.join("usage-release").exists() {
        assert!(
            Instant::now() < deadline,
            "parent did not release its owned child"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn transferred_leases_outlive_the_launcher_before_application_initialization() {
    use lucis_rover_platform::process::RunningProcess;
    use std::process::Command;

    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "updates::tests::owned_usage_child",
            "--ignored",
            "--nocapture",
        ])
        .env("LUCIS_ROVER_USAGE_TEST_ROOT", &temp.0)
        .env("LUCIS_ROVER_USAGE_TEST_MODE", "launcher");
    let mut process = RunningProcess::start(&mut command, 4096).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !temp.0.join("usage-ready").exists() || process.primary_status().is_none() {
        assert!(
            Instant::now() < deadline,
            "owned launcher/child did not finish handoff"
        );
        assert!(
            process.poll().unwrap().is_none(),
            "{:?}",
            String::from_utf8_lossy(process.recent_stderr())
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(process.primary_status().unwrap().success());
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert_eq!(
        fs::read(
            temp.0
                .join("app")
                .join("1.0")
                .join("sub")
                .join("helper.exe")
        )
        .unwrap(),
        b"owned helper"
    );
    fs::write(temp.0.join("usage-release"), b"release").unwrap();
    loop {
        if let Some(status) = process.poll().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "owned descendant did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        cleanup(&temp.0, &["1.0".to_owned()]).unwrap().removed,
        ["1.0"]
    );
}

#[test]
fn partial_retirement_blocks_late_direct_startup_and_resumes_without_replay() {
    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let directory = temp.0.join("app").join("1.0");
    let late_start = FileReference::open_snapshot(&directory.join(APP)).unwrap();
    let cleaned = cleanup(&temp.0, &["1.0".to_owned()]).unwrap();
    assert!(cleaned.removed.is_empty());
    assert_eq!(fs::read(directory.join(APP)).unwrap(), b"owned application");
    assert!(!directory.join("sub").join("helper.exe").exists());
    assert!(use_version(&temp.0, "1.0").is_err());
    assert!(for_launch(&temp.0, "1.0").is_err());
    assert_eq!(retiring_versions(&temp.0).unwrap(), ["1.0"]);
    drop(late_start);
    assert_eq!(
        cleanup(&temp.0, &["1.0".to_owned()]).unwrap().removed,
        ["1.0"]
    );
    assert!(retiring_versions(&temp.0).unwrap().is_empty());
    assert!(use_version(&temp.0, "1.0").is_err());
    assert_eq!(
        fs::read(directory.join(LIFECYCLE_FILE)).unwrap(),
        lifecycle::RETIRED_DOCUMENT
    );
}

#[test]
fn startup_leases_need_no_writes() {
    let temp = Temp::new();
    publish_package(&temp.0, "1.0", &ordinary(), APP).unwrap();
    let resource = temp.0.join("app").join("1.0").join(LIFECYCLE_FILE);
    let original = fs::metadata(&resource).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&resource, permissions).unwrap();
    let mut before: Vec<_> = fs::read_dir(&temp.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let usage = use_version(&temp.0, "1.0").unwrap();
    assert!(for_launch(&temp.0, "1.0").unwrap().is_some());
    let mut after: Vec<_> = fs::read_dir(&temp.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    before.sort();
    after.sort();
    assert_eq!(before, after);
    assert_eq!(fs::read(&resource).unwrap(), LIFECYCLE_DOCUMENT);
    drop(usage);
    fs::set_permissions(&resource, original).unwrap();
}
