use super::*;

#[test]
fn failed_marker_archival_retains_published_output_and_restart_protection_until_explicit_retry() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    store.edit().unwrap().text = "accepted pending state".into();
    let marker = store.export_recovery().unwrap();
    let recovered = osfs::read(&marker).unwrap();
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    let selected = snapshot.live.clone();
    let mut blocker = None;
    assert!(
        store
            .resolve_snapshot_using(snapshot, selected, |_| {
                blocker = Some(FileReference::open_snapshot(&marker).unwrap());
            })
            .unwrap_err()
            .to_string()
            .contains("reopen review")
    );
    assert_eq!(fixture.open().value().text, "accepted pending state");
    assert_eq!(osfs::read(&marker).unwrap(), recovered);
    assert!(store.is_dirty());
    assert!(store.save().is_err());
    drop(blocker);
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    let selected = snapshot.live.clone();
    let files = store.resolve_snapshot(snapshot, selected).unwrap();
    assert_eq!(osfs::read(&files.recovery).unwrap(), recovered);
    assert!(!store.is_dirty());
    assert!(store.recovery().unwrap().is_none());
    assert_eq!(fixture.open().value().text, "accepted pending state");
}

#[test]
fn resolution_archives_exact_inputs_and_newer_live_state_before_create_only_publication() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    let mut other = fixture.open();
    other.edit().unwrap().text = "external state".into();
    other.save().unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    let reference = FileReference::open(&fixture.path()).unwrap();
    store.edit().unwrap().text = "earlier pending state".into();
    let marker = store.export_recovery().unwrap();
    let recovered = osfs::read(&marker).unwrap();
    store.edit().unwrap().text = "newer accepted state".into();
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    assert_eq!(
        snapshot.saved.as_ref().unwrap().as_ref().unwrap().text,
        "external state"
    );
    assert_eq!(
        snapshot.recovered.as_ref().unwrap().as_ref().unwrap().text,
        "earlier pending state"
    );
    let selected = snapshot.live.clone();
    let files = store.resolve_snapshot(snapshot, selected).unwrap();
    assert_eq!(
        osfs::read(files.primary.as_ref().unwrap()).unwrap(),
        original
    );
    assert!(
        reference
            .matches_path(files.primary.as_ref().unwrap())
            .unwrap()
    );
    assert_eq!(osfs::read(&files.recovery).unwrap(), recovered);
    let live: serde_json::Value =
        serde_json::from_slice(&osfs::read(&files.live).unwrap()).unwrap();
    assert_eq!(live["pending"]["text"], "newer accepted state");
    assert_eq!(fixture.open().value().text, "newer accepted state");
    assert!(!store.is_dirty());
    assert!(store.recovery().unwrap().is_none());
    store.edit().unwrap().text = "later ordinary save".into();
    store.save().unwrap();
    assert_eq!(fixture.open().value().text, "later ordinary save");
    assert_eq!(osfs::read(&files.recovery).unwrap(), recovered);
}

#[test]
fn a_post_archive_destination_race_keeps_foreign_bytes_original_archive_and_restart_inhibitor() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    store.edit().unwrap().text = "accepted pending state".into();
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    let selected = snapshot.live.clone();
    let error = store
        .resolve_snapshot_using(snapshot, selected, |path| {
            assert!(store_marker(path).is_file());
            osfs::write(path, b"foreign destination race").unwrap();
        })
        .unwrap_err();
    assert!(error.to_string().contains("reopen review"));
    assert_eq!(
        osfs::read(&fixture.path()).unwrap(),
        b"foreign destination race"
    );
    assert!(store.is_dirty());
    assert_eq!(
        store.recovery().unwrap().unwrap().pending.text,
        "accepted pending state"
    );
    let archive = fs::read_dir(&fixture.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains(".saved-recovery-")
        })
        .unwrap();
    assert_eq!(osfs::read(&archive).unwrap(), original);
    assert_eq!(store.value().text, "accepted pending state");

    fn store_marker(path: &Path) -> PathBuf {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push(".recovery.json");
        path.with_file_name(name)
    }
}

#[test]
fn reviewed_revisions_and_replaced_recovery_objects_are_rejected_without_archiving_inputs() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.edit().unwrap().text = "original".into();
    store.save().unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    store.edit().unwrap().text = "pending".into();
    let marker = store.export_recovery().unwrap();
    let recovered = osfs::read(&marker).unwrap();
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    let selected = snapshot.live.clone();
    store.edit().unwrap().text = "later live edit".into();
    assert!(
        store
            .resolve_snapshot(snapshot, selected)
            .unwrap_err()
            .to_string()
            .contains("live configuration changed")
    );
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    assert_eq!(osfs::read(&marker).unwrap(), recovered);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 2);

    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    assert!(osfs::open_for_update(&fixture.path()).is_err());
    let selected = snapshot.live.clone();
    let retired = fixture.0.join("externally-retired-recovery.json");
    fs::rename(&marker, &retired).unwrap();
    osfs::write(&marker, b"foreign replacement recovery").unwrap();
    assert!(
        store
            .resolve_snapshot(snapshot, selected)
            .unwrap_err()
            .to_string()
            .contains("replaced")
    );
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    assert_eq!(
        osfs::read(&marker).unwrap(),
        b"foreign replacement recovery"
    );
    assert_eq!(osfs::read(&retired).unwrap(), recovered);
    assert_eq!(store.value().text, "later live edit");
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 3);
}

#[test]
fn explicit_native_resolution_preserves_raw_names_display_aliases_and_recovery_origins() {
    let fixture = Fixture::new();
    let name = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
    let path = fixture.0.join(&name);
    let alias = fixture.0.join(name.to_string_lossy().as_ref());
    osfs::write(&alias, b"foreign display alias").unwrap();
    let mut store = JsonStore::open(&path, 4096, Document::default()).unwrap();
    store.edit().unwrap().text = "native original".into();
    store.save().unwrap();
    let original = osfs::read(&path).unwrap();
    store.edit().unwrap().text = "native pending".into();
    let marker = store.export_recovery().unwrap();
    let marker_alias = PathBuf::from(marker.to_string_lossy().as_ref());
    osfs::write(&marker_alias, b"foreign recovery alias").unwrap();
    let snapshot = store.recovery_snapshot(store.value().clone()).unwrap();
    assert_eq!(snapshot.origin.as_ref(), Some(&path));
    let selected = snapshot.live.clone();
    let files = store.resolve_snapshot(snapshot, selected).unwrap();
    assert_eq!(
        osfs::read(files.primary.as_ref().unwrap()).unwrap(),
        original
    );
    assert_eq!(osfs::read(&alias).unwrap(), b"foreign display alias");
    assert_eq!(
        osfs::read(&marker_alias).unwrap(),
        b"foreign recovery alias"
    );
    assert_eq!(
        JsonStore::open(&path, 4096, Document::default())
            .unwrap()
            .value()
            .text,
        "native pending"
    );
    #[derive(Deserialize)]
    struct Origin {
        #[serde(with = "lucis_rover_core::path_serde")]
        source: PathBuf,
    }
    let origin: Origin = serde_json::from_slice(&osfs::read(&files.live).unwrap()).unwrap();
    assert_eq!(origin.source, path);
}
