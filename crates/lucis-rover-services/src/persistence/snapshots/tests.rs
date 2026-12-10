use super::*;
use lucis_rover_platform::fs::osfs;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, sync::mpsc, thread, time::Duration};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-config-snapshot-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        for name in ["config", "backup", "version"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        Self(root)
    }

    fn config(&self) -> PathBuf {
        self.0.join("config")
    }

    fn backup(&self) -> PathBuf {
        self.0.join("backup")
    }

    fn marker(&self) -> PathBuf {
        self.0.join("version").join(".restore-config")
    }

    fn request(&self) {
        assert!(request_restore(&self.backup(), &self.marker(), true).unwrap());
    }

    fn restore(&self) -> io::Result<Option<usize>> {
        restore_requested(&self.backup(), &self.marker(), Some(&self.config()))
    }

    fn snapshot_bytes(&self) -> Vec<u8> {
        osfs::read(&self.backup().join(SNAPSHOT)).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in ["config", "backup", "version"] {
            let directory = self.0.join(name);
            for entry in fs::read_dir(os_path(&directory)).unwrap() {
                osfs::remove_file(&entry.unwrap().path()).unwrap();
            }
            osfs::remove_dir(&directory).unwrap();
        }
        for entry in fs::read_dir(&self.0).unwrap() {
            osfs::remove_file(&entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn archived_bytes(directory: &Path, kind: &str) -> Vec<Vec<u8>> {
    fs::read_dir(os_path(directory))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().as_encoded_bytes();
            name.windows(kind.len())
                .any(|part| part == kind.as_bytes())
                .then(|| osfs::read(&path).unwrap())
        })
        .collect()
}

#[test]
fn exact_native_primary_and_recovery_restore_retains_current_inputs_and_hashes() {
    let fixture = Fixture::new();
    let name = OsString::from_wide(&[
        b's' as u16,
        0xd800,
        b'.' as u16,
        b'j' as u16,
        b's' as u16,
        b'o' as u16,
        b'n' as u16,
    ]);
    let primary = fixture.config().join(name);
    let alias = fixture.config().join("s\u{fffd}.json");
    let selected = b" \r\n{ \"chosen\": \"old version\" }\n\t";
    osfs::write(&primary, selected).unwrap();
    osfs::write(&alias, br#"{"separate":"display alias"}"#).unwrap();
    let mut pending = JsonStore::open(&primary, 4096, serde_json::Value::Null).unwrap();
    pending
        .capture(&serde_json::json!({"pending": "old version"}))
        .unwrap();
    let recovery_path = pending.export_recovery().unwrap();
    let selected_recovery = osfs::read(&recovery_path).unwrap();
    let ignored = archive_name(&primary, "saved-recovery").unwrap();
    osfs::write(&ignored, b"preserved old archive, not live configuration").unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    fixture.request();
    let current = b"corrupt current primary";
    let current_recovery = b"corrupt current recovery";
    osfs::write(&primary, current).unwrap();
    osfs::write(&recovery_path, current_recovery).unwrap();
    let original = FileReference::open(&primary).unwrap();
    let original_recovery = FileReference::open(&recovery_path).unwrap();

    assert_eq!(fixture.restore().unwrap(), Some(3));
    assert_eq!(osfs::read(&primary).unwrap(), selected);
    assert_eq!(osfs::read(&recovery_path).unwrap(), selected_recovery);
    assert_eq!(
        osfs::read(&alias).unwrap(),
        br#"{"separate":"display alias"}"#
    );
    assert_eq!(
        osfs::read(&ignored).unwrap(),
        b"preserved old archive, not live configuration"
    );
    let archives: Vec<_> = fs::read_dir(os_path(&fixture.config()))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        archives
            .iter()
            .any(|path| original.matches_path(path).unwrap())
    );
    assert!(
        archives
            .iter()
            .any(|path| original_recovery.matches_path(path).unwrap())
    );
    let saved_inputs = archived_bytes(&fixture.config(), ".saved-recovery-");
    let resolved_markers = archived_bytes(&fixture.config(), ".resolved-");
    assert!(saved_inputs.contains(&current.to_vec()));
    assert!(resolved_markers.contains(&current_recovery.to_vec()));
    let recovered: serde_json::Value = serde_json::from_slice(&selected_recovery).unwrap();
    assert_eq!(
        recovered["base"].as_str().unwrap(),
        blake3::hash(selected).to_hex().as_str()
    );
    assert_eq!(fixture.restore().unwrap(), None);
    assert!(!fixture.marker().exists());
    assert_eq!(
        archived_bytes(fixture.marker().parent().unwrap(), ".completed-").len(),
        1
    );
}

#[test]
fn replacement_backups_archive_previous_snapshots_without_overwriting_legacy_files() {
    let fixture = Fixture::new();
    let legacy = fixture.backup().join("settings.json");
    let current = fixture.config().join("settings.json");
    osfs::write(&legacy, br#"{"legacy":"keep"}"#).unwrap();
    osfs::write(&current, br#"{"setting":1}"#).unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    let first = fixture.snapshot_bytes();
    let reference = FileReference::open(&fixture.backup().join(SNAPSHOT)).unwrap();
    osfs::write(&current, b" \n{\"setting\":2}\t").unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    assert_eq!(osfs::read(&legacy).unwrap(), br#"{"legacy":"keep"}"#);
    assert!(archived_bytes(&fixture.backup(), ".saved-recovery-").contains(&first));
    assert!(
        fs::read_dir(fixture.backup())
            .unwrap()
            .any(|entry| { reference.matches_path(&entry.unwrap().path()).unwrap() })
    );
    let second = FileReference::open(&fixture.backup().join(SNAPSHOT)).unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    assert!(
        second
            .matches_path(&fixture.backup().join(SNAPSHOT))
            .unwrap()
    );
}

#[test]
fn partial_restore_stays_paused_until_explicit_retry_of_the_original_snapshot() {
    let fixture = Fixture::new();
    let a = fixture.config().join("a.json");
    let b = fixture.config().join("b.json");
    for path in [&a, &b] {
        osfs::write(path, br#"{"version":"old"}"#).unwrap();
    }
    backup(&fixture.config(), &fixture.backup()).unwrap();
    fixture.request();
    for path in [&a, &b] {
        osfs::write(path, br#"{"version":"current"}"#).unwrap();
    }
    let error = restore_using(
        &fixture.backup(),
        &fixture.marker(),
        Some(&fixture.config()),
        |_| Err(io::Error::other("injected late acknowledgment failure")),
    )
    .unwrap_err();
    assert!(error.to_string().contains("at least 1 confirmed"));
    assert_eq!(osfs::read(&a).unwrap(), br#"{"version":"old"}"#);
    assert_eq!(osfs::read(&b).unwrap(), br#"{"version":"current"}"#);
    let request = osfs::read(&fixture.marker()).unwrap();
    assert!(
        fixture
            .restore()
            .unwrap_err()
            .to_string()
            .contains("not replayed")
    );
    assert_eq!(osfs::read(&fixture.marker()).unwrap(), request);
    for path in [&a, &b] {
        osfs::write(path, br#"{"version":"edited after failure"}"#).unwrap();
    }
    backup(&fixture.config(), &fixture.backup()).unwrap();
    retry_restore(&fixture.backup(), &fixture.marker()).unwrap();
    assert_eq!(fixture.restore().unwrap(), Some(2));
    for path in [&a, &b] {
        assert_eq!(osfs::read(path).unwrap(), br#"{"version":"old"}"#);
    }
    let archives = archived_bytes(&fixture.config(), ".saved-recovery-");
    assert!(archives.contains(&br#"{"version":"current"}"#.to_vec()));
    assert!(archives.contains(&br#"{"version":"edited after failure"}"#.to_vec()));
}

#[test]
fn malformed_selected_json_is_preserved_in_backup_but_never_partially_restored() {
    let fixture = Fixture::new();
    let a = fixture.config().join("a.json");
    let b = fixture.config().join("b.json");
    osfs::write(&a, br#"{"chosen":1}"#).unwrap();
    osfs::write(&b, b"{]").unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    fixture.request();
    osfs::write(&a, br#"{"current":2}"#).unwrap();
    osfs::write(&b, br#"{"current":3}"#).unwrap();
    assert!(fixture.restore().is_err());
    assert_eq!(osfs::read(&a).unwrap(), br#"{"current":2}"#);
    assert_eq!(osfs::read(&b).unwrap(), br#"{"current":3}"#);
    assert_eq!(fs::read_dir(fixture.config()).unwrap().count(), 2);
    let request = load_request(&fixture.backup(), &fixture.marker())
        .unwrap()
        .unwrap();
    assert_eq!(request.value().phase, Phase::Requested);
}

#[test]
fn legacy_backups_and_empty_restore_markers_are_archived_without_losing_current_bytes() {
    let fixture = Fixture::new();
    let primary = fixture.config().join("settings.json");
    osfs::write(
        &fixture.backup().join("settings.json"),
        b"\n{\"legacy\":1}\t",
    )
    .unwrap();
    osfs::write(&primary, br#"{"current":2}"#).unwrap();
    osfs::write(&fixture.marker(), b"").unwrap();
    let marker = FileReference::open(&fixture.marker()).unwrap();
    assert_eq!(fixture.restore().unwrap(), Some(1));
    assert_eq!(osfs::read(&primary).unwrap(), b"\n{\"legacy\":1}\t");
    assert!(
        archived_bytes(&fixture.config(), ".saved-recovery-")
            .contains(&br#"{"current":2}"#.to_vec())
    );
    assert!(
        fs::read_dir(fixture.marker().parent().unwrap())
            .unwrap()
            .any(|entry| { marker.matches_path(&entry.unwrap().path()).unwrap() })
    );
}

#[test]
fn invalid_names_future_or_corrupt_snapshots_and_size_failures_keep_all_inputs() {
    let fixture = Fixture::new();
    let config = fixture.config().join("settings.json");
    osfs::write(&config, br#"{"original":1}"#).unwrap();
    backup(&fixture.config(), &fixture.backup()).unwrap();
    let original = fixture.snapshot_bytes();
    let outside = fixture.0.join("outside.json");
    osfs::write(&outside, br#"{"foreign":1}"#).unwrap();
    for name in [
        r"..\outside.json",
        r"C:\outside.json",
        "settings.json:stream.json",
    ] {
        let snapshot = Snapshot {
            version: VERSION,
            files: vec![Entry {
                name: name.into(),
                content: STANDARD.encode(b"{}"),
            }],
        };
        osfs::write(
            &fixture.backup().join(SNAPSHOT),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        assert!(request_restore(&fixture.backup(), &fixture.marker(), true).is_err());
        assert!(!fixture.marker().exists());
    }
    for bytes in [b"{]".as_slice(), br#"{"version":99,"files":[]}"#] {
        osfs::write(&fixture.backup().join(SNAPSHOT), bytes).unwrap();
        assert!(backup(&fixture.config(), &fixture.backup()).is_err());
        assert_eq!(fixture.snapshot_bytes(), bytes);
    }
    osfs::write(&fixture.backup().join(SNAPSHOT), &original).unwrap();
    let large = fs::File::create(fixture.config().join("large.json")).unwrap();
    large.set_len(MAX_FILE + 1).unwrap();
    drop(large);
    assert!(backup(&fixture.config(), &fixture.backup()).is_err());
    assert_eq!(fixture.snapshot_bytes(), original);
    assert_eq!(osfs::read(&outside).unwrap(), br#"{"foreign":1}"#);
    assert_eq!(osfs::read(&config).unwrap(), br#"{"original":1}"#);
}

#[test]
fn explicit_cancellation_archives_bad_requests_without_mutating_current_settings() {
    let fixture = Fixture::new();
    let primary = fixture.config().join("settings.json");
    osfs::write(&primary, br#"{"current":1}"#).unwrap();
    let marker = fixture.marker();
    let recovery = marker.with_file_name(".restore-config.recovery.json");
    osfs::write(&marker, b"unsupported restore marker").unwrap();
    osfs::write(&recovery, b"unsupported recovery marker").unwrap();
    let first = FileReference::open(&marker).unwrap();
    let second = FileReference::open(&recovery).unwrap();
    cancel_restore(&marker).unwrap();
    assert_eq!(fixture.restore().unwrap(), None);
    assert_eq!(osfs::read(&primary).unwrap(), br#"{"current":1}"#);
    let files: Vec<_> = fs::read_dir(marker.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(files.iter().any(|path| first.matches_path(path).unwrap()));
    assert!(files.iter().any(|path| second.matches_path(path).unwrap()));
}

#[test]
fn backup_waits_for_cooperating_configuration_writes_before_capturing_bytes() {
    let fixture = Fixture::new();
    let config = fixture.config();
    let destination = fixture.backup();
    let primary = config.join("settings.json");
    osfs::write(&primary, br#"{"before":1}"#).unwrap();
    let lock = lock_directory_writes(&config).unwrap();
    let (started, waiting) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        started.send(()).unwrap();
        backup(&config, &destination)
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    thread::sleep(Duration::from_millis(50));
    assert!(!worker.is_finished());
    osfs::write(&primary, br#"{"confirmed":2}"#).unwrap();
    drop(lock);
    worker.join().unwrap().unwrap();
    fixture.request();
    osfs::write(&primary, br#"{"current":3}"#).unwrap();
    assert!(restore_requested(&fixture.backup(), &fixture.marker(), None).is_err());
    assert_eq!(osfs::read(&primary).unwrap(), br#"{"current":3}"#);
    assert_eq!(fixture.restore().unwrap(), Some(1));
    assert_eq!(osfs::read(&primary).unwrap(), br#"{"confirmed":2}"#);
}

#[test]
fn unwinding_restoration_keeps_a_started_barrier_without_replaying_uncheckpointed_data() {
    let fixture = Fixture::new();
    let first = fixture.config().join("a.json");
    let second = fixture.config().join("b.json");
    for path in [&first, &second] {
        osfs::write(path, br#"{"chosen":1}"#).unwrap();
    }
    backup(&fixture.config(), &fixture.backup()).unwrap();
    fixture.request();
    for path in [&first, &second] {
        osfs::write(path, br#"{"current":2}"#).unwrap();
    }
    let panicked = std::panic::catch_unwind(|| {
        restore_using(
            &fixture.backup(),
            &fixture.marker(),
            Some(&fixture.config()),
            |_| panic!("owned restore acknowledgment panicked"),
        )
    });
    assert!(panicked.is_err());
    let request = load_request(&fixture.backup(), &fixture.marker())
        .unwrap()
        .unwrap();
    assert_eq!(request.value().phase, Phase::Started);
    assert_eq!(request.value().completed, 0);
    assert_eq!(osfs::read(&first).unwrap(), br#"{"chosen":1}"#);
    assert_eq!(osfs::read(&second).unwrap(), br#"{"current":2}"#);
    assert!(
        fixture
            .restore()
            .unwrap_err()
            .to_string()
            .contains("not replayed")
    );
    assert_eq!(osfs::read(&second).unwrap(), br#"{"current":2}"#);
}
