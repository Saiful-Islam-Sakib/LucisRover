use super::*;

#[test]
fn legacy_unknown_records_remain_unknown_when_unlinked_and_invalid_identity_or_resolution_is_preserved()
 {
    let fixture = Fixture::new();
    let connection = conn();
    let legacy = Document {
        version: 2,
        conns: vec![connection.clone()],
        change: Some(ChangeRecord {
            request_id: None,
            change: Change::Remove { connection },
            receipt: Some(Receipt::Unconfirmed),
            settled: false,
            resolution: None,
        }),
    };
    osfs::write(&fixture.path(), serde_json::to_vec(&legacy).unwrap()).unwrap();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    assert!(metadata.pending_change().unwrap().request_id.is_none());
    let review = metadata.recovery_review().unwrap();
    let files = metadata
        .resolve_recovery(review, SnapshotChoice::Current, true)
        .unwrap();
    let loaded = Metadata::open(&fixture.path()).unwrap();
    assert!(loaded.connections().is_empty());
    assert!(loaded.ready().is_ok());
    let json: serde_json::Value =
        serde_json::from_slice(&osfs::read(&fixture.path()).unwrap()).unwrap();
    assert_eq!(json["change"]["receipt"], "unconfirmed");
    assert_eq!(json["change"]["resolution"], "unlinked");
    assert!(json["change"].get("request_id").is_none());
    let original = osfs::read(files.primary.as_ref().unwrap()).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&original).unwrap()["version"],
        2
    );

    for (version, identity, resolution, settled) in [
        (2, Some("a".repeat(32)), None, false),
        (
            3,
            Some("private-fixture-not-a-request-identity".into()),
            None,
            false,
        ),
        (3, None, Some(Resolution::Unlinked), true),
        (3, None, Some(Resolution::Unlinked), false),
    ] {
        let mut invalid = legacy.clone();
        invalid.version = version;
        let record = invalid.change.as_mut().unwrap();
        record.request_id = identity;
        record.resolution = resolution;
        record.settled = settled;
        let bytes = serde_json::to_vec(&invalid).unwrap();
        osfs::write(&fixture.path(), &bytes).unwrap();
        let error = match Metadata::open(&fixture.path()) {
            Ok(_) => panic!("An invalid request identity/unlink must remain blocked"),
            Err(error) => error,
        };
        assert!(!error.contains("private-fixture-not-a-request-identity"));
        assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
    }
}

#[test]
fn corrupt_primary_is_presented_with_valid_recovery_and_both_exact_inputs_survive_resolution() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    let mut connection = conn();
    connection.automount = true;
    metadata.save(std::slice::from_ref(&connection)).unwrap();
    osfs::write(&fixture.path(), b"owned corrupt primary").unwrap();
    connection.name = "Accepted pending state".into();
    assert!(metadata.save(std::slice::from_ref(&connection)).is_err());
    let marker = metadata.recover(std::slice::from_ref(&connection)).unwrap();
    let original_marker = osfs::read(&marker).unwrap();
    drop(metadata);

    let mut restarted = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(restarted.connections(), [connection]);
    assert!(restarted.recovery_warning().unwrap().contains("primary"));
    assert!(restarted.ready().is_err());
    let review = restarted.recovery_review().unwrap();
    assert!(review.saved.is_err());
    assert_eq!(review.recovered, Ok(Some(1)));
    let files = restarted
        .resolve_recovery(review, SnapshotChoice::Recovery, false)
        .unwrap();
    assert_eq!(
        osfs::read(files.primary.as_ref().unwrap()).unwrap(),
        b"owned corrupt primary"
    );
    assert_eq!(osfs::read(&files.recovery).unwrap(), original_marker);
    assert!(restarted.recovery_warning().is_none());
    assert!(restarted.ready().is_ok());
    let loaded = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(loaded.connections()[0].name, "Accepted pending state");
    assert!(!loaded.connections()[0].automount);
    assert!(loaded.ready().is_ok());
}

#[test]
fn invalid_or_future_recovery_is_explicitly_archived_without_hiding_the_valid_primary() {
    for contents in [
        b"owned malformed recovery with private-fixture-value".as_slice(),
        br#"{"version":99,"source":"C:\\owned\\cloud.json","base":null,"pending":{"version":1,"conns":[]}}"#,
    ] {
        let fixture = Fixture::new();
        let mut metadata = Metadata::open(&fixture.path()).unwrap();
        let mut connection = conn();
        connection.automount = true;
        metadata.save(std::slice::from_ref(&connection)).unwrap();
        let original = osfs::read(&fixture.path()).unwrap();
        let marker = fixture.0.join("cloud.json.recovery.json");
        osfs::write(&marker, contents).unwrap();
        let mut loaded = Metadata::open(&fixture.path()).unwrap();
        assert_eq!(loaded.connections(), [connection]);
        assert!(loaded.ready().is_err());
        assert!(!loaded.recovery_warning().unwrap().contains("private-fixture-value"));
        let review = loaded.recovery_review().unwrap();
        assert!(review.recovered.is_err());
        let files = loaded.resolve_recovery(review, SnapshotChoice::Saved, false).unwrap();
        assert_eq!(osfs::read(files.primary.as_ref().unwrap()).unwrap(), original);
        assert_eq!(osfs::read(&files.recovery).unwrap(), contents);
        assert!(loaded.ready().is_ok());
        assert!(!loaded.connections()[0].automount);
    }
}

#[test]
fn unresolved_request_stays_gated_until_explicit_unlink_keeps_receipt_backend_and_other_shortcuts()
{
    let fixture = Fixture::new();
    let backend = fixture.0.join("owned-backend.conf");
    osfs::write(&backend, b"owned unchanged backend fixture").unwrap();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    let mut connection = conn();
    connection.automount = true;
    let mut other = connection.clone();
    other.id = "other_remote".into();
    metadata.save(&[connection.clone(), other.clone()]).unwrap();
    metadata
        .begin_change(
            Change::Remove {
                connection: connection.clone(),
            },
            metadata.connections().to_vec().as_slice(),
        )
        .unwrap();
    metadata.record_receipt(Receipt::Unconfirmed).unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    let review = metadata.recovery_review().unwrap();
    metadata
        .resolve_recovery(review, SnapshotChoice::Current, false)
        .unwrap();
    assert!(metadata.ready().is_err());
    assert!(metadata.connections()[0].automount);
    assert_eq!(
        metadata.pending_change().unwrap().receipt,
        Some(Receipt::Unconfirmed)
    );
    let review = metadata.recovery_review().unwrap();
    let files = metadata
        .resolve_recovery(review, SnapshotChoice::Current, true)
        .unwrap();
    assert_eq!(
        osfs::read(files.primary.as_ref().unwrap()).unwrap(),
        original
    );
    assert!(metadata.ready().is_ok());
    other.automount = false;
    assert_eq!(metadata.connections(), [other]);
    assert_eq!(
        osfs::read(&backend).unwrap(),
        b"owned unchanged backend fixture"
    );
    let loaded = Metadata::open(&fixture.path()).unwrap();
    assert!(loaded.ready().is_ok());
    let json: serde_json::Value =
        serde_json::from_slice(&osfs::read(&fixture.path()).unwrap()).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["change"]["receipt"], "unconfirmed");
    assert_eq!(json["change"]["resolution"], "unlinked");
    assert_eq!(json["change"]["settled"], true);
    let live: serde_json::Value =
        serde_json::from_slice(&osfs::read(&files.live).unwrap()).unwrap();
    assert_eq!(live["pending"]["change"]["receipt"], "unconfirmed");
    assert_eq!(live["pending"]["change"]["settled"], false);
}

#[test]
fn identical_public_requests_with_distinct_identities_cannot_erase_one_another_without_unlink() {
    let fixture = Fixture::new();
    let mut first = Metadata::open(&fixture.path()).unwrap();
    let connection = conn();
    first.save(std::slice::from_ref(&connection)).unwrap();
    let mut second = Metadata::open(&fixture.path()).unwrap();
    let change = Change::Remove {
        connection: connection.clone(),
    };
    first
        .begin_change(change.clone(), std::slice::from_ref(&connection))
        .unwrap();
    first.record_receipt(Receipt::Unconfirmed).unwrap();
    assert!(
        second
            .begin_change(change, std::slice::from_ref(&connection))
            .is_err()
    );
    assert!(second.record_receipt(Receipt::Unconfirmed).is_err());
    let marker = second.recover(std::slice::from_ref(&connection)).unwrap();
    let primary = osfs::read(&fixture.path()).unwrap();
    let recovered = osfs::read(&marker).unwrap();
    let mut loaded = Metadata::open(&fixture.path()).unwrap();
    let review = loaded.recovery_review().unwrap();
    assert_eq!(review.pending.len(), 2);
    assert_ne!(review.pending[0].request_id, review.pending[1].request_id);
    assert!(review.requires_unlink(SnapshotChoice::Current));
    assert!(
        loaded
            .resolve_recovery(review, SnapshotChoice::Saved, false)
            .is_err()
    );
    assert_eq!(osfs::read(&fixture.path()).unwrap(), primary);
    assert_eq!(osfs::read(&marker).unwrap(), recovered);
    let review = loaded.recovery_review().unwrap();
    let files = loaded
        .resolve_recovery(review, SnapshotChoice::Saved, true)
        .unwrap();
    assert_eq!(
        osfs::read(files.primary.as_ref().unwrap()).unwrap(),
        primary
    );
    assert_eq!(osfs::read(&files.recovery).unwrap(), recovered);
    assert!(loaded.connections().is_empty());
    assert!(loaded.ready().is_ok());
}

#[test]
fn newer_known_receipt_for_the_same_request_is_preserved_without_inference_or_forced_unlink() {
    let fixture = Fixture::new();
    let mut metadata = Metadata::open(&fixture.path()).unwrap();
    metadata
        .begin_change(
            Change::Save {
                previous: None,
                connection: conn(),
            },
            &[],
        )
        .unwrap();
    {
        let _reader = osfs::open_snapshot(&fixture.path()).unwrap();
        assert!(metadata.record_receipt(Receipt::Saved).is_err());
    }
    let review = metadata.recovery_review().unwrap();
    assert_eq!(review.pending.len(), 2);
    assert_eq!(review.pending[0].request_id, review.pending[1].request_id);
    assert!(!review.requires_unlink(SnapshotChoice::Current));
    assert!(review.requires_unlink(SnapshotChoice::Saved));
    metadata
        .resolve_recovery(review, SnapshotChoice::Current, false)
        .unwrap();
    let loaded = Metadata::open(&fixture.path()).unwrap();
    assert_eq!(
        loaded.pending_change().unwrap().receipt,
        Some(Receipt::Saved)
    );
    assert!(loaded.connections().is_empty());
    assert!(loaded.ready().is_err());
}
