use super::*;
use crate::cloud::Kind;
use lucis_rover_ops::osfs;
use std::{collections::BTreeMap, fs, path::PathBuf};

mod recovery;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-cloud-metadata-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("not-a-file")).unwrap();
        osfs::write(
            root.join("cloud.json.unreadable").as_path(),
            b"owned recovery",
        )
        .unwrap();
        Self(root)
    }

    fn path(&self) -> PathBuf {
        self.0.join(FILE)
    }

    fn dirs(&self) -> AppDirs {
        AppDirs {
            config: Some(self.0.clone()),
            data: Some(self.0.clone()),
            cache: None,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().unwrap() == "not-a-file" {
                continue;
            }
            if let Err(error) = osfs::remove_file(&path) {
                panic!("Couldn't clean owned cloud metadata: {error}");
            }
        }
        fs::remove_dir(self.0.join("not-a-file")).unwrap();
        fs::remove_dir(&self.0).unwrap();
    }
}

fn conn() -> Conn {
    Conn {
        id: "mp010203".into(),
        name: "Owned fixture".into(),
        kind: Kind::Sftp,
        values: BTreeMap::new(),
        root: String::new(),
        letter: None,
        folder: None,
        automount: false,
        read_only: false,
    }
}

#[test]
fn missing_metadata_is_empty_but_bad_or_future_input_is_preserved_and_rejected() {
    let fixture = Fixture::new();
    assert!(load_at(&fixture.path()).unwrap().is_empty());
    for bytes in [
        b"".as_slice(),
        b"{]",
        b"{}",
        b"\xff",
        br#"{"conns":null}"#,
        br#"{"version":4,"conns":[]}"#,
        br#"{"version":1,"conns":[]}trailing"#,
        br#"{"conns":[{"id":"mp010203","name":"owned","kind":"private-input-not-for-diagnostics"}]}"#,
    ] {
        osfs::write(&fixture.path(), bytes).unwrap();
        let error = load_at(&fixture.path()).unwrap_err();
        assert!(error.contains("kept"), "{error}");
        assert!(!error.contains("private-input-not-for-diagnostics"));
        assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
        assert_eq!(
            osfs::read(&fixture.0.join("cloud.json.unreadable")).unwrap(),
            b"owned recovery"
        );
    }
}

#[test]
fn metadata_round_trips_legacy_versions_and_native_names_without_reading_the_alias() {
    let fixture = Fixture::new();
    let mut connection = conn();
    connection.id = "ch\u{1eef} Qu\u{1ed1}c ng\u{1eef}".into();
    let connection_json = serde_json::to_string(&connection).unwrap();
    for version in ["", "\"version\":0,", "\"version\":1,"] {
        let text = format!("{{{version}\"conns\":[{connection_json}]}}");
        osfs::write(&fixture.path(), text).unwrap();
        assert_eq!(load_at(&fixture.path()).unwrap(), [connection.clone()]);
    }
    save_to(&fixture.dirs(), &[connection.clone()]).unwrap();
    assert_eq!(load_at(&fixture.path()).unwrap(), [connection.clone()]);
    osfs::write(&fixture.0.join("native"), b"owned alias, not JSON").unwrap();
    osfs::write(
        &fixture.0.join("native. "),
        serde_json::to_vec(&Document {
            version: VERSION,
            conns: vec![connection.clone()],
            change: None,
        })
        .unwrap(),
    )
    .unwrap();
    assert_eq!(load_at(&fixture.0.join("native. ")).unwrap(), [connection]);
    assert_eq!(
        osfs::read(&fixture.0.join("native")).unwrap(),
        b"owned alias, not JSON"
    );
}

#[test]
fn duplicate_or_ambiguous_remote_ids_cannot_be_adopted_as_connections() {
    let fixture = Fixture::new();
    let mut connection = conn();
    for id in [
        "",
        "C",
        "-remote",
        "remote:",
        "remote,host=elsewhere",
        "../remote",
    ] {
        connection.id = id.into();
        let bytes = serde_json::to_vec(&Document {
            version: VERSION,
            conns: vec![connection.clone()],
            change: None,
        })
        .unwrap();
        osfs::write(&fixture.path(), &bytes).unwrap();
        assert!(load_at(&fixture.path()).is_err());
        assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
    }
    connection = conn();
    let bytes = serde_json::to_vec(&Document {
        version: VERSION,
        conns: vec![connection.clone(), connection],
        change: None,
    })
    .unwrap();
    osfs::write(&fixture.path(), &bytes).unwrap();
    assert!(load_at(&fixture.path()).unwrap_err().contains("duplicate"));
    assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
}

#[test]
fn unavailable_non_file_and_oversized_inputs_do_not_become_missing_metadata() {
    let fixture = Fixture::new();
    assert!(load_at(&fixture.0.join("not-a-file")).is_err());
    osfs::write(&fixture.path(), br#"{"version":1,"conns":[]}"#).unwrap();
    {
        let _writer = osfs::open_for_update(&fixture.path()).unwrap();
        assert!(load_at(&fixture.path()).is_err());
    }
    assert!(load_at(&fixture.path()).unwrap().is_empty());
    let file = osfs::open_for_update(&fixture.path()).unwrap();
    file.set_len(MAX_BYTES + 1).unwrap();
    drop(file);
    assert!(load_at(&fixture.path()).unwrap_err().contains("read limit"));
    assert_eq!(
        osfs::metadata(&fixture.path()).unwrap().len(),
        MAX_BYTES + 1
    );
    assert!(
        save_to(
            &AppDirs {
                config: None,
                data: None,
                cache: None
            },
            &[]
        )
        .is_err()
    );
}

#[test]
fn secret_and_unsupported_metadata_fields_are_rejected_without_echoing_or_replacing_them() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    for (kind, key) in [
        (Kind::Sftp, "pass"),
        (Kind::Sftp, "key_file_pass"),
        (Kind::S3, "secret_access_key"),
        (Kind::Drive, "token"),
        (Kind::Sftp, "unsupported_key"),
    ] {
        let mut connection = conn();
        connection.kind = kind;
        connection
            .values
            .insert(key.into(), "owned-secret-fixture-not-a-credential".into());
        let bytes = serde_json::to_vec(&Document {
            version: VERSION,
            conns: vec![connection.clone()],
            change: None,
        })
        .unwrap();
        osfs::write(&fixture.path(), &bytes).unwrap();
        let error = load_at(&fixture.path()).unwrap_err();
        assert!(error.contains("secret or unsupported"));
        assert!(!error.contains("owned-secret-fixture"));
        assert!(metadata.save(&[connection]).is_err());
        assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
    }
}

#[test]
fn accepted_changes_and_known_receipts_survive_restart_before_connections_are_replaced() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    let mut connection = conn();
    connection.automount = true;
    let change = Change::Save {
        previous: None,
        connection: connection.clone(),
    };
    metadata.begin_change(change.clone(), &[]).unwrap();
    let restarted = Metadata::open(&fixture.path()).unwrap();
    assert!(restarted.connections().is_empty());
    assert_eq!(restarted.pending_change().unwrap().change, change);
    assert_eq!(restarted.pending_change().unwrap().receipt, None);
    assert!(restarted.ready().is_err());
    metadata.record_receipt(Receipt::Saved).unwrap();
    let restarted = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(
        restarted.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    assert!(restarted.connections().is_empty());
    metadata.finish_change(false).unwrap();
    let restarted = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(restarted.connections(), [connection]);
    assert!(restarted.ready().is_ok());
    assert!(restarted.pending_change().is_none());
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.path()).unwrap()).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["change"]["receipt"], "saved");
    assert_eq!(json["change"]["settled"], true);
}

#[test]
fn unconfirmed_changes_cannot_erase_known_receipts_or_settle_without_explicit_reconciliation() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    let connection = conn();
    metadata.save(std::slice::from_ref(&connection)).unwrap();
    metadata
        .begin_change(
            Change::Remove {
                connection: connection.clone(),
            },
            std::slice::from_ref(&connection),
        )
        .unwrap();
    metadata.record_receipt(Receipt::Unconfirmed).unwrap();
    assert!(metadata.finish_change(false).is_err());
    assert!(metadata.ready().is_err());
    assert!(metadata.save(&[]).is_err());
    metadata.record_receipt(Receipt::Deleted).unwrap();
    let bytes = fs::read(fixture.path()).unwrap();
    assert!(metadata.record_receipt(Receipt::Unconfirmed).is_err());
    assert!(metadata.record_receipt(Receipt::Saved).is_err());
    assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
    metadata.finish_change(false).unwrap();
    assert!(
        Metadata::open(&fixture.path())
            .unwrap()
            .connections()
            .is_empty()
    );
}

#[test]
fn completed_change_and_receipt_survive_failed_save_export_and_metadata_only_retry() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    let mut connection = conn();
    connection.automount = true;
    metadata
        .begin_change(
            Change::Save {
                previous: None,
                connection,
            },
            &[],
        )
        .unwrap();
    metadata.record_receipt(Receipt::Saved).unwrap();
    let before = fs::read(fixture.path()).unwrap();
    {
        let _reader = osfs::open_snapshot(&fixture.path()).unwrap();
        assert!(metadata.finish_change(true).is_err());
        assert!(metadata.is_dirty());
        assert!(!metadata.connections()[0].automount);
        assert_eq!(fs::read(fixture.path()).unwrap(), before);
    }
    let connections = metadata.connections().to_vec();
    let recovery = metadata.recover(&connections).unwrap();
    let recovered: serde_json::Value =
        serde_json::from_slice(&fs::read(&recovery).unwrap()).unwrap();
    assert_eq!(recovered["pending"]["change"]["receipt"], "saved");
    assert_eq!(recovered["pending"]["change"]["settled"], true);
    assert_eq!(recovered["pending"]["conns"][0]["automount"], false);
    assert!(metadata.retry_change_persistence().is_err());
    assert_eq!(fs::read(fixture.path()).unwrap(), before);

    fs::remove_file(recovery).unwrap();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(
        metadata.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    metadata.finish_change(true).unwrap();
    metadata.retry_change_persistence().unwrap();
    assert!(metadata.ready().is_ok());
    assert!(!Metadata::open(&fixture.path()).unwrap().connections()[0].automount);
}

#[test]
fn invalid_or_secret_intents_are_rejected_without_mutating_the_saved_metadata() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    metadata.save(&[]).unwrap();
    let before = fs::read(fixture.path()).unwrap();
    let mut connection = conn();
    connection
        .values
        .insert("pass".into(), "owned-secret-not-a-credential".into());
    let error = metadata
        .begin_change(
            Change::Save {
                previous: None,
                connection,
            },
            &[],
        )
        .unwrap_err();
    assert!(!error.to_string().contains("owned-secret"));
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    assert!(
        metadata
            .begin_change(Change::Remove { connection: conn() }, &[])
            .is_err()
    );
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    let mut document = Document {
        version: VERSION,
        conns: Vec::new(),
        change: Some(ChangeRecord {
            request_id: None,
            change: Change::Save {
                previous: None,
                connection: conn(),
            },
            receipt: None,
            settled: false,
            resolution: None,
        }),
    };
    for (version, receipt, settled) in [
        (1, None, false),
        (2, Some(Receipt::Deleted), false),
        (2, Some(Receipt::Unconfirmed), true),
        (2, None, true),
    ] {
        document.version = version;
        let record = document.change.as_mut().unwrap();
        record.receipt = receipt;
        record.settled = settled;
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(fixture.path(), &bytes).unwrap();
        assert!(Metadata::open(&fixture.path()).is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
    }
}
