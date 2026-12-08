use super::*;
use lucis_rover_ops::osfs;
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, thread};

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

#[derive(Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
        assert!(store.save().is_err());
        assert_eq!(osfs::read(&fixture.path()).unwrap(), old);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }
    store.save().unwrap();
    assert_eq!(fixture.open().value().text, "after");
    assert!(!store.is_dirty());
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
