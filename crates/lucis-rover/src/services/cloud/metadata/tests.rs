use super::*;
use crate::cloud::Kind;
use lucis_rover_ops::osfs;
use std::{collections::BTreeMap, fs, path::PathBuf};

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
        for name in [
            FILE,
            "cloud.json.tmp",
            "cloud.json.unreadable",
            "native",
            "native. ",
        ] {
            if let Err(error) = osfs::remove_file(&self.0.join(name))
                && error.kind() != io::ErrorKind::NotFound
            {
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
        br#"{"version":2,"conns":[]}"#,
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
