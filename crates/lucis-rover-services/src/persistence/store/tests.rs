use super::*;
use lucis_rover_ops::osfs;
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, thread};

mod merging;
mod reconciliation;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lucis-json-store-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> PathBuf {
        self.0.join("state.json")
    }

    fn open(&self) -> JsonStore<Document> {
        JsonStore::open(&self.path(), 4096, Document::default()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(os_path(&self.0)).unwrap() {
            let path = entry.unwrap().path();
            if let Err(error) = osfs::remove_file(&path) {
                panic!("Couldn't clean owned JSON store fixture: {error}");
            }
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Document {
    version: u32,
    text: String,
}

#[test]
fn cooperating_snapshots_preserve_newer_bytes_and_keep_the_rejected_edit_dirty() {
    let fixture = Fixture::new();
    let mut first = fixture.open();
    let mut stale = fixture.open();
    first.edit().unwrap().text = "first saved state".into();
    first.save().unwrap();
    assert_eq!(fixture.open().value().text, "first saved state");
    let bytes = osfs::read(&fixture.path()).unwrap();

    stale.edit().unwrap().text = "stale unsaved edit".into();
    assert!(stale.save().unwrap_err().to_string().contains("changed"));
    assert!(stale.is_dirty());
    assert_eq!(stale.value().text, "stale unsaved edit");
    assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    first.save().unwrap();
    assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
}

#[test]
fn background_publication_can_wait_for_a_cooperating_writer_without_replacing_its_result() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "waiting state".into();
    let lock = lock_directory_writes(&fixture.0).unwrap();
    let (started, waiting) = std::sync::mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        started.send(()).unwrap();
        store.save()?;
        Ok::<_, io::Error>(store)
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    thread::sleep(Duration::from_millis(50));
    assert!(!worker.is_finished());
    drop(lock);
    let store = worker.join().unwrap().unwrap();
    assert!(!store.is_dirty());
    assert_eq!(fixture.open().value().text, "waiting state");
}

#[test]
fn changed_corrupt_or_missing_files_are_not_overwritten_by_the_loaded_snapshot() {
    let fixture = Fixture::new();
    let mut original = fixture.open();
    original.edit().unwrap().text = "original".into();
    original.save().unwrap();
    for changed in [
        b"not JSON".as_slice(),
        b"",
        br#"{"version":2,"text":"external"}"#,
    ] {
        let mut loaded = fixture.open();
        loaded.edit().unwrap().text = "unsaved".into();
        osfs::write(&fixture.path(), changed).unwrap();
        assert!(loaded.save().is_err());
        assert!(loaded.is_dirty());
        assert_eq!(osfs::read(&fixture.path()).unwrap(), changed);
        osfs::write(
            &fixture.path(),
            serde_json::to_vec(original.value()).unwrap(),
        )
        .unwrap();
    }
    let mut loaded = fixture.open();
    loaded.edit().unwrap().text = "must not recreate a removed target".into();
    osfs::remove_file(&fixture.path()).unwrap();
    assert!(loaded.save().is_err());
    assert!(!fixture.path().exists());
    assert!(JsonStore::open(&fixture.path(), 4096, Document::default()).is_ok());
}

#[test]
fn an_unconfirmed_published_save_is_acknowledged_on_retry_without_replacing_it_again() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "confirmed only after readback".into();
    let mut blocker = None;
    let error = store
        .save_using(|path| blocker = Some(osfs::open_for_update(path).unwrap()))
        .unwrap_err();
    assert!(error.to_string().contains("may have been published"));
    assert!(store.is_dirty());
    assert_eq!(store.value().text, "confirmed only after readback");
    drop(blocker);
    let published = FileReference::open(&fixture.path()).unwrap();
    assert_eq!(fixture.open().value(), store.value());
    store.save().unwrap();
    assert!(!store.is_dirty());
    assert!(published.matches_path(&fixture.path()).unwrap());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}

#[test]
fn conflicting_writers_and_native_delete_sharing_fail_before_losing_existing_data() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "before".into();
    store.save().unwrap();
    let old = osfs::read(&fixture.path()).unwrap();
    store.edit().unwrap().text = "after".into();
    let lock = writer_lock(&fixture.0).unwrap();
    let (mut store, error) = thread::spawn(move || {
        let error = store.save().unwrap_err();
        (store, error)
    })
    .join()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(osfs::read(&fixture.path()).unwrap(), old);
    assert!(store.is_dirty());
    drop(lock);
    {
        let _reader = osfs::open_snapshot(&fixture.path()).unwrap();
        let error = store.save().unwrap_err().to_string();
        assert!(error.contains("Couldn't publish configuration staging"));
        assert!(error.contains(&fixture.path().display().to_string()));
        assert_eq!(osfs::read(&fixture.path()).unwrap(), old);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }
    store.save().unwrap();
    assert_eq!(fixture.open().value().text, "after");
    assert!(!store.is_dirty());
}

#[test]
fn temporary_delete_sharing_retries_only_the_same_created_configuration() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "before".into();
    store.save().unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    let mut reader = Some(osfs::open_snapshot(&fixture.path()).unwrap());
    store.edit().unwrap().text = "after".into();
    let mut staged = None;
    let mut pauses = 0;
    store
        .save_with_lock_wait(
            Duration::ZERO,
            |_| {},
            |_| {
                assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
                let entries: Vec<_> = fs::read_dir(&fixture.0)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| path != &fixture.path())
                    .collect();
                assert_eq!(entries.len(), 1);
                let reference = FileReference::open(&entries[0]).unwrap();
                if let Some(staged) = &staged {
                    assert_eq!(reference.identity(), *staged);
                }
                staged = Some(reference.identity());
                pauses += 1;
                if pauses == 2 {
                    drop(reader.take());
                }
            },
        )
        .unwrap();
    assert!(pauses >= 2);
    assert_eq!(
        FileReference::open(&fixture.path()).unwrap().identity(),
        staged.unwrap()
    );
    assert_eq!(fixture.open().value().text, "after");
    assert!(!store.is_dirty());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}

#[test]
fn publication_retry_rechecks_changed_primary_and_new_recovery_without_replacing_either() {
    for recovery in [false, true] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.edit().unwrap().text = "before".into();
        store.save().unwrap();
        let original = osfs::read(&fixture.path()).unwrap();
        let mut reader = Some(osfs::open_snapshot(&fixture.path()).unwrap());
        store.edit().unwrap().text = "pending".into();
        let changed = if recovery {
            store.recovery_path().unwrap()
        } else {
            fixture.path()
        };
        let mut pauses = 0;
        let error = store
            .save_with_lock_wait(
                Duration::ZERO,
                |_| {},
                |_| {
                    pauses += 1;
                    drop(reader.take());
                    osfs::write(&changed, b"external input must survive").unwrap();
                },
            )
            .unwrap_err()
            .to_string();
        assert_eq!(pauses, 1);
        assert!(error.contains(if recovery {
            "recovery entry appeared"
        } else {
            "configuration changed"
        }));
        assert_eq!(
            osfs::read(&changed).unwrap(),
            b"external input must survive"
        );
        if recovery {
            assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
        }
        assert_eq!(
            fs::read_dir(&fixture.0).unwrap().count(),
            1 + usize::from(recovery)
        );
        assert!(store.is_dirty());
        assert_eq!(store.value().text, "pending");
    }
}

#[test]
fn bounded_native_writes_preserve_display_aliases_and_legacy_temp_files() {
    let fixture = Fixture::new();
    let raw = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
    let path = fixture.0.join(&raw);
    let alias = fixture.0.join(raw.to_string_lossy().as_ref());
    osfs::write(&alias, b"foreign display alias").unwrap();
    let mut legacy_temp = raw.clone();
    legacy_temp.push(".tmp");
    let legacy_temp = fixture.0.join(legacy_temp);
    osfs::write(&legacy_temp, b"foreign legacy temp").unwrap();
    let mut store = JsonStore::open(&path, 128, Document::default()).unwrap();
    store.edit().unwrap().text = "native state".into();
    store.save().unwrap();
    assert_eq!(
        JsonStore::open(&path, 128, Document::default())
            .unwrap()
            .value()
            .text,
        "native state"
    );
    let saved = osfs::read(&path).unwrap();
    store.edit().unwrap().text = "x".repeat(256);
    assert!(store.save().unwrap_err().to_string().contains("128-byte"));
    assert!(store.is_dirty());
    assert_eq!(osfs::read(&path).unwrap(), saved);
    assert_eq!(osfs::read(&alias).unwrap(), b"foreign display alias");
    assert_eq!(osfs::read(&legacy_temp).unwrap(), b"foreign legacy temp");
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 3);
}

#[test]
fn recovery_keeps_both_versions_and_a_changed_revision_cannot_reuse_an_old_export() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    let mut other = fixture.open();
    other.edit().unwrap().text = "newer external state".into();
    other.save().unwrap();
    let newer = osfs::read(&fixture.path()).unwrap();

    store.edit().unwrap().text = "pending recovered state".into();
    assert!(store.save().is_err());
    let path = store.export_recovery().unwrap();
    let recovered = osfs::read(&path).unwrap();
    assert_eq!(osfs::read(&fixture.path()).unwrap(), newer);
    assert_eq!(
        store.recovery().unwrap().unwrap().pending.text,
        "pending recovered state"
    );
    assert!(store.is_dirty());
    let reference = FileReference::open(&path).unwrap();
    assert_eq!(store.export_recovery().unwrap(), path);
    assert!(reference.matches_path(&path).unwrap());

    other.edit().unwrap().text = "must not bypass recovery".into();
    assert!(other.save().unwrap_err().to_string().contains("recovery"));
    store.edit().unwrap().text = "a different unsaved revision".into();
    assert!(store.is_dirty());
    assert_eq!(
        store.export_recovery().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(osfs::read(&path).unwrap(), recovered);
    assert_eq!(osfs::read(&fixture.path()).unwrap(), newer);
}

#[test]
fn recovery_readback_failure_does_not_allow_close_and_retry_does_not_republish() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "retained until confirmed".into();
    let mut blocker = None;
    let error = store
        .export_recovery_using(|path| blocker = Some(osfs::open_for_update(path).unwrap()))
        .unwrap_err();
    assert!(error.to_string().contains("readback failed"));
    assert!(store.is_dirty());
    assert!(!fixture.path().exists());
    drop(blocker);
    let reference = FileReference::open(&store.recovery_path().unwrap()).unwrap();
    let path = store
        .export_recovery_using(|_| panic!("Confirmed retry must not republish"))
        .unwrap();
    assert!(reference.matches_path(&path).unwrap());
    assert!(store.is_dirty());
    assert_eq!(
        store.recovery().unwrap().unwrap().pending.text,
        "retained until confirmed"
    );
}

#[test]
fn invalid_or_unreadable_recovery_cannot_be_bypassed_by_a_primary_save() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    store.edit().unwrap().text = "pending".into();
    let path = store.export_recovery().unwrap();
    let valid = osfs::read(&path).unwrap();
    let mut future: serde_json::Value = serde_json::from_slice(&valid).unwrap();
    future["version"] = 2.into();
    store.edit().unwrap().text = "later pending".into();
    for bad in [b"{]".to_vec(), serde_json::to_vec(&future).unwrap()] {
        osfs::write(&path, &bad).unwrap();
        assert!(store.save().is_err());
        assert!(store.recovery().is_err());
        assert!(store.is_dirty());
        assert_eq!(osfs::read(&path).unwrap(), bad);
        assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    }
    osfs::write(&path, &valid).unwrap();
    let _writer = osfs::open_for_update(&path).unwrap();
    assert!(store.save().is_err());
    assert!(store.recovery().is_err());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
}

#[test]
fn native_recovery_names_and_source_paths_do_not_adopt_their_display_aliases() {
    #[derive(Deserialize)]
    struct Origin {
        #[serde(with = "lucis_rover_core::path_serde")]
        source: PathBuf,
    }

    let fixture = Fixture::new();
    let raw = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
    let path = fixture.0.join(&raw);
    let alias = fixture.0.join(raw.to_string_lossy().as_ref());
    let mut store = JsonStore::open(&path, 4096, Document::default()).unwrap();
    store.edit().unwrap().text = "native pending".into();
    osfs::write(&path, b"foreign source bytes").unwrap();
    osfs::write(&alias, b"foreign display alias").unwrap();
    let recovery_path = store.recovery_path().unwrap();
    let recovery_alias = PathBuf::from(recovery_path.to_string_lossy().as_ref());
    osfs::write(&recovery_alias, b"foreign recovery display alias").unwrap();
    assert_eq!(store.export_recovery().unwrap(), recovery_path);
    let recovered = osfs::read(&recovery_path).unwrap();
    let origin: Origin = serde_json::from_slice(&recovered).unwrap();
    assert_eq!(origin.source, path);
    assert_eq!(
        store.recovery().unwrap().unwrap().pending.text,
        "native pending"
    );
    assert_eq!(osfs::read(&path).unwrap(), b"foreign source bytes");
    assert_eq!(osfs::read(&alias).unwrap(), b"foreign display alias");
    assert_eq!(
        osfs::read(&recovery_alias).unwrap(),
        b"foreign recovery display alias"
    );
}
