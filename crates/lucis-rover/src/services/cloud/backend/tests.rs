use super::*;
use std::{cell::RefCell, collections::VecDeque};

struct Fake {
    dumps: VecDeque<String>,
    providers: String,
    writes: Vec<Vec<String>>,
    obscured: Vec<String>,
    check_error: Option<String>,
    check_reply: String,
    warning: Option<String>,
    reply: String,
    replies: VecDeque<String>,
    authorize_error: Option<String>,
    dump_error: Option<String>,
}

fn connection(kind: Kind) -> Conn {
    Conn {
        id: "mp010203".into(),
        name: "Owned injected fixture".into(),
        kind,
        values: if kind == Kind::Sftp {
            [("host".into(), "fixture.invalid".into())].into()
        } else {
            Remote::new()
        },
        root: String::new(),
        letter: None,
        folder: None,
        automount: true,
        read_only: false,
    }
}

fn provider(kind: Kind) -> String {
    let mut fields: BTreeMap<String, (bool, &str, &str)> = kind
        .fields()
        .iter()
        .map(|field| {
            (
                field.key.to_owned(),
                (
                    field.kind == FieldKind::Secret && field.key != "secret_access_key",
                    field.default,
                    if field.kind == FieldKind::Check {
                        "bool"
                    } else {
                        "string"
                    },
                ),
            )
        })
        .collect();
    if kind == Kind::Ftp {
        fields.insert("tls".into(), (false, "false", "bool"));
        fields.insert("explicit_tls".into(), (false, "false", "bool"));
    }
    if kind == Kind::S3 {
        fields.insert("env_auth".into(), (false, "false", "bool"));
    }
    if kind.oauth() {
        fields.insert("token".into(), (false, "", "string"));
    }
    if kind == Kind::Drive {
        fields.insert("scope".into(), (false, "drive", "string"));
    }
    serde_json::json!([{
        "Name": kind.rclone_type(),
        "Options": fields.into_iter().map(|(name, (password, default, kind))| {
            serde_json::json!({"Name":name, "IsPassword":password, "DefaultStr":default, "Type":kind})
        }).collect::<Vec<_>>(),
    }]).to_string()
}

fn dump(conn: &Conn, values: &[(&str, &str)]) -> String {
    let mut remote: Remote = values
        .iter()
        .map(|(key, value)| ((*key).into(), (*value).into()))
        .collect();
    remote.insert("type".into(), conn.kind.rclone_type().into());
    serde_json::to_string(&Configuration::from([(conn.id.clone(), remote)])).unwrap()
}

fn opaque(value: &str) -> String {
    "A".repeat(((16 + value.len()) * 4).div_ceil(3))
}

impl Fake {
    fn new(kind: Kind, before: &str, after: &str) -> Self {
        Self {
            dumps: [before.to_owned(), after.to_owned()].into(),
            providers: provider(kind),
            writes: Vec::new(),
            obscured: Vec::new(),
            check_error: None,
            check_reply: "[]".into(),
            warning: None,
            reply: r#"{"State":"","Error":""}"#.into(),
            replies: VecDeque::new(),
            authorize_error: None,
            dump_error: None,
        }
    }

    fn save(
        &mut self,
        conn: &Conn,
        previous: Option<&Conn>,
        secrets: Remote,
        receipts: &RefCell<Vec<Receipt>>,
    ) -> Result<(), String> {
        save(
            self,
            Save {
                connection: conn,
                previous,
                secrets: &secrets,
                sign_in: false,
                cancel: &AtomicBool::new(false),
            },
            &|_| {},
            &|receipt| {
                receipts.borrow_mut().push(receipt);
                Ok(())
            },
        )
    }
}

impl Backend for Fake {
    fn read(&mut self, args: &[&str], _: u64, _: Option<&AtomicBool>) -> Result<String, String> {
        match args {
            ["config", "dump"] if self.dump_error.is_some() => {
                Err(self.dump_error.take().unwrap())
            }
            ["config", "dump"] => Ok(self.dumps.pop_front().expect("unexpected configuration read")),
            ["config", "providers"] => Ok(self.providers.clone()),
            ["obscure", value] => {
                self.obscured.push((*value).into());
                Ok(opaque(value))
            }
            ["authorize", ..] if self.authorize_error.is_some() => {
                Err(self.authorize_error.take().unwrap())
            }
            ["authorize", ..] => Ok(r#"{"access_token":"owned-token-not-a-credential","refresh_token":"owned-refresh"}"#.into()),
            ["lsjson", ..] => self.check_error.take().map_or_else(|| Ok(self.check_reply.clone()), Err),
            _ => panic!("Unexpected injected read command"),
        }
    }

    fn mutate(&mut self, args: &[&str]) -> Result<Reply, String> {
        self.writes
            .push(args.iter().map(|arg| (*arg).into()).collect());
        Ok(Reply {
            stdout: self
                .replies
                .pop_front()
                .unwrap_or_else(|| self.reply.clone()),
            warning: self.warning.take(),
        })
    }
}

#[test]
fn ordinary_private_key_records_remain_compatible_with_backend_preflight() {
    for key in [r"C:\owned\key", r"owned\key", r"..\owned\key"] {
        let mut conn = connection(Kind::Sftp);
        conn.values.insert("key_file".into(), key.into());
        let before = dump(&conn, &[("host", "fixture.invalid"), ("key_file", key)]);
        let mut backend = Fake::new(conn.kind, &before, &before);
        let receipts = RefCell::new(Vec::new());
        backend
            .save(&conn, Some(&conn), Remote::new(), &receipts)
            .unwrap();
        assert!(backend.writes[0].contains(&format!("key_file={key}")));
        assert_eq!(*receipts.borrow(), [Receipt::Saved]);
    }
}

#[test]
fn private_key_literal_namespaces_require_exact_backend_acknowledgment() {
    let mut conn = connection(Kind::Sftp);
    conn.values
        .insert("key_file".into(), r"C:\owned\key ".into());
    let literal = dump(
        &conn,
        &[
            ("host", "fixture.invalid"),
            ("key_file", r"\\?\C:\owned\key "),
        ],
    );
    let mut backend = Fake::new(conn.kind, "{}", &literal);
    let receipts = RefCell::new(Vec::new());
    backend.save(&conn, None, Remote::new(), &receipts).unwrap();
    assert!(backend.writes[0].contains(&r"key_file=\\?\C:\owned\key ".into()));
    assert_eq!(*receipts.borrow(), [Receipt::Saved]);

    let legacy = dump(
        &conn,
        &[("host", "fixture.invalid"), ("key_file", r"C:\owned\key ")],
    );
    let mut backend = Fake::new(conn.kind, &legacy, &literal);
    let receipts = RefCell::new(Vec::new());
    let error = backend
        .save(&conn, Some(&conn), Remote::new(), &receipts)
        .unwrap_err();
    assert!(error.contains("no longer matches"), "{error}");
    assert!(backend.writes.is_empty());
    assert!(receipts.borrow().is_empty());
}

#[test]
fn mount_preflight_does_not_adopt_legacy_private_key_aliases_or_mutate_configuration() {
    let mut conn = connection(Kind::Sftp);
    conn.values
        .insert("key_file".into(), r"C:\owned\key ".into());
    for (key, matches) in [
        (r"\\?\C:\owned\key ", true),
        (r"C:\owned\key ", false),
        (r"C:\owned\key", false),
    ] {
        let current = dump(&conn, &[("host", "fixture.invalid"), ("key_file", key)]);
        let mut backend = Fake::new(conn.kind, &current, "{}");
        let result = confirm_connection(&mut backend, &conn, &AtomicBool::new(false));
        assert_eq!(result.is_ok(), matches, "{result:?}");
        assert!(backend.writes.is_empty());
        assert!(backend.obscured.is_empty());
    }
}

#[test]
fn a_cancelled_or_failed_browser_sign_in_reports_the_backend_unchanged() {
    let conn = connection(Kind::OneDrive);
    for failure in ["The command was cancelled.", "rclone exited with code 1."] {
        let mut backend = Fake::new(conn.kind, "{}", "{}");
        backend.authorize_error = Some(failure.into());
        let receipts = RefCell::new(Vec::new());
        assert_eq!(
            backend
                .save(&conn, None, Remote::new(), &receipts)
                .unwrap_err(),
            failure
        );
        assert!(backend.writes.is_empty());
        assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
    }
}

#[test]
fn a_failed_configuration_read_before_any_write_reports_the_backend_unchanged() {
    let conn = connection(Kind::Sftp);
    let before = dump(&conn, &[("host", "fixture.invalid")]);
    let failure = "rclone timed out.";
    for previous in [None, Some(&conn)] {
        let mut backend = Fake::new(conn.kind, &before, &before);
        backend.dump_error = Some(failure.into());
        let receipts = RefCell::new(Vec::new());
        let error = backend
            .save(&conn, previous, Remote::new(), &receipts)
            .unwrap_err();
        assert_eq!(error, failure);
        assert!(backend.writes.is_empty());
        assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
    }
    let mut backend = Fake::new(conn.kind, &before, &before);
    backend.dump_error = Some(failure.into());
    let receipts = RefCell::new(Vec::new());
    let error = remove(&mut backend, &conn, &|receipt| {
        receipts.borrow_mut().push(receipt);
        Ok(())
    })
    .unwrap_err();
    assert_eq!(error, failure);
    assert!(backend.writes.is_empty());
    assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
}

const GRAPH_FAILURE: &str =
    r#"{"State":"","Error":"Failed to query root for drive: HTTP error 400"}"#;

#[test]
fn a_failed_new_connection_is_removed_from_rclone_so_nothing_is_left_to_resolve() {
    let conn = connection(Kind::Sftp);
    let left = dump(&conn, &[("host", "fixture.invalid")]);
    let mut backend = Fake::new(conn.kind, "{}", &left);
    backend.dumps.push_back("{}".into());
    backend.reply = GRAPH_FAILURE.into();
    let receipts = RefCell::new(Vec::new());
    let error = backend
        .save(&conn, None, Remote::new(), &receipts)
        .unwrap_err();
    assert!(error.starts_with("Adding the connection didn't work, and nothing was kept"));
    assert!(error.contains("Failed to query root"));
    assert_eq!(backend.writes.len(), 2);
    assert_eq!(backend.writes[1], ["config", "delete", conn.id.as_str()]);
    assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
}

#[test]
fn another_remote_changing_meanwhile_does_not_stop_a_failed_create_from_settling() {
    let conn = connection(Kind::Sftp);
    let before = r#"{"other":{"type":"sftp","host":"other.invalid","token":"old"}}"#;
    let refreshed = r#"{"other":{"type":"sftp","host":"other.invalid","token":"new"}}"#;
    let mut backend = Fake::new(conn.kind, before, refreshed);
    backend.reply = GRAPH_FAILURE.into();
    let receipts = RefCell::new(Vec::new());
    assert!(backend.save(&conn, None, Remote::new(), &receipts).is_err());
    assert_eq!(backend.writes.len(), 1);
    assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
}

#[test]
fn an_unconfirmed_cleanup_or_a_failed_edit_keeps_the_outcome_unresolved() {
    let conn = connection(Kind::Sftp);
    let left = dump(&conn, &[("host", "fixture.invalid")]);
    let mut backend = Fake::new(conn.kind, "{}", &left);
    backend.dumps.push_back(left.clone());
    backend.reply = GRAPH_FAILURE.into();
    let receipts = RefCell::new(Vec::new());
    let error = backend
        .save(&conn, None, Remote::new(), &receipts)
        .unwrap_err();
    assert!(error.contains("Couldn't confirm"));
    assert!(receipts.borrow().is_empty());

    let mut backend = Fake::new(conn.kind, &left, &left);
    backend.reply = GRAPH_FAILURE.into();
    let error = backend
        .save(&conn, Some(&conn), Remote::new(), &receipts)
        .unwrap_err();
    assert!(error.contains("Failed to query root"));
    assert_eq!(backend.writes.len(), 1);
    assert!(receipts.borrow().is_empty());
}

#[test]
fn create_collisions_and_changed_existing_remotes_stop_before_mutation() {
    let conn = connection(Kind::Sftp);
    let before = dump(&conn, &[("host", "foreign.invalid")]);
    let mut backend = Fake::new(conn.kind, &before, "{}");
    let receipts = RefCell::new(Vec::new());
    assert!(
        backend
            .save(&conn, None, Remote::new(), &receipts)
            .unwrap_err()
            .contains("already exists")
    );
    assert!(backend.writes.is_empty());
    assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
    receipts.borrow_mut().clear();
    let mut backend = Fake::new(conn.kind, &before, "{}");
    assert!(
        backend
            .save(&conn, Some(&conn), Remote::new(), &receipts)
            .unwrap_err()
            .contains("no longer matches")
    );
    assert!(backend.writes.is_empty());
    assert!(receipts.borrow().is_empty());
}

#[test]
fn terminal_reply_requires_fresh_expected_readback_and_preservation_of_other_remotes() {
    let conn = connection(Kind::Sftp);
    for after in [
        "{}".into(),
        dump(&conn, &[("host", "old.invalid")]),
        format!(
            r#"{{"{}":{{"type":"ftp","host":"fixture.invalid"}}}}"#,
            conn.id
        ),
    ] {
        let mut backend = Fake::new(conn.kind, "{}", &after);
        let receipts = RefCell::new(Vec::new());
        assert!(backend.save(&conn, None, Remote::new(), &receipts).is_err());
        assert_eq!(backend.writes.len(), 1);
        assert!(receipts.borrow().is_empty());
        assert!(
            !backend
                .writes
                .iter()
                .any(|args| args.get(1).is_some_and(|arg| arg == "delete"))
        );
    }
    let mut backend = Fake::new(
        conn.kind,
        r#"{"other":{"type":"sftp","host":"other.invalid"}}"#,
        &dump(&conn, &[("host", "fixture.invalid")]),
    );
    let receipts = RefCell::new(Vec::new());
    assert!(backend.save(&conn, None, Remote::new(), &receipts).is_err());
    assert!(receipts.borrow().is_empty());
}

#[test]
fn password_obscuring_is_explicit_and_raw_api_keys_are_not_double_obscured() {
    let conn = connection(Kind::Sftp);
    let secret = "owned-password-not-a-credential";
    let encoded = opaque(secret);
    let after = dump(&conn, &[("host", "fixture.invalid"), ("pass", &encoded)]);
    let mut backend = Fake::new(conn.kind, "{}", &after);
    let receipts = RefCell::new(Vec::new());
    backend
        .save(
            &conn,
            None,
            [("pass".into(), secret.into())].into(),
            &receipts,
        )
        .unwrap();
    assert_eq!(backend.obscured, [secret]);
    assert!(backend.writes[0].contains(&"--no-obscure".into()));
    assert!(backend.writes[0].contains(&format!("pass={encoded}")));
    assert!(!backend.writes[0].contains(&format!("pass={secret}")));
    assert_eq!(*receipts.borrow(), [Receipt::Saved]);
    let mut backend = Fake::new(
        conn.kind,
        "{}",
        &dump(
            &conn,
            &[("host", "fixture.invalid"), ("pass", "wrong-opaque")],
        ),
    );
    receipts.borrow_mut().clear();
    assert!(
        backend
            .save(
                &conn,
                None,
                [("pass".into(), secret.into())].into(),
                &receipts
            )
            .is_err()
    );
    assert!(receipts.borrow().is_empty());

    let mut conn = connection(Kind::S3);
    conn.values
        .insert("access_key_id".into(), "owned-public-id".into());
    let after = dump(
        &conn,
        &[
            ("access_key_id", "owned-public-id"),
            ("secret_access_key", secret),
            ("env_auth", "false"),
        ],
    );
    let mut backend = Fake::new(conn.kind, "{}", &after);
    backend
        .save(
            &conn,
            None,
            [("secret_access_key".into(), secret.into())].into(),
            &receipts,
        )
        .unwrap();
    assert!(backend.obscured.is_empty());
    assert!(backend.writes[0].contains(&format!("secret_access_key={secret}")));
}

#[test]
fn unchanged_passwords_and_advanced_fields_survive_updates_and_failed_checks_never_rollback() {
    let mut previous = connection(Kind::Sftp);
    previous.values.insert("host".into(), "old.invalid".into());
    let conn = connection(Kind::Sftp);
    let before = dump(
        &conn,
        &[
            ("host", "old.invalid"),
            ("pass", "owned-existing-opaque"),
            ("advanced", "retain-me"),
        ],
    );
    let after = dump(
        &conn,
        &[
            ("host", "fixture.invalid"),
            ("pass", "owned-existing-opaque"),
            ("advanced", "retain-me"),
        ],
    );
    let mut backend = Fake::new(conn.kind, &before, &after);
    backend.check_error = Some("injected connection failure".into());
    let receipts = RefCell::new(Vec::new());
    let error = backend
        .save(&conn, Some(&previous), Remote::new(), &receipts)
        .unwrap_err();
    assert!(
        error.contains("saved") && error.contains("kept") && error.contains("no rollback"),
        "{error}"
    );
    assert_eq!(*receipts.borrow(), [Receipt::Saved]);
    assert!(backend.writes.iter().all(|args| args[1] == "update"));
    assert!(
        backend.writes[0]
            .iter()
            .all(|arg| !arg.starts_with("pass="))
    );

    let after = dump(
        &conn,
        &[
            ("host", "fixture.invalid"),
            ("pass", "foreign-opaque"),
            ("advanced", "retain-me"),
        ],
    );
    let mut backend = Fake::new(conn.kind, &before, &after);
    receipts.borrow_mut().clear();
    assert!(
        backend
            .save(&conn, Some(&previous), Remote::new(), &receipts)
            .is_err()
    );
    assert!(receipts.borrow().is_empty());
}

#[test]
fn deletion_acknowledgment_requires_absence_and_never_ignores_changed_backend_identity() {
    let conn = connection(Kind::Sftp);
    let before = dump(&conn, &[("host", "fixture.invalid")]);
    for after in [&before, r#"{"other":{"type":"ftp"}}"#] {
        let mut backend = Fake::new(conn.kind, &before, after);
        let receipts = RefCell::new(Vec::new());
        assert!(
            remove(&mut backend, &conn, &|receipt| {
                receipts.borrow_mut().push(receipt);
                Ok(())
            })
            .is_err()
        );
        assert!(receipts.borrow().is_empty());
    }
    let mut backend = Fake::new(conn.kind, &before, "{}");
    let receipts = RefCell::new(Vec::new());
    remove(&mut backend, &conn, &|receipt| {
        receipts.borrow_mut().push(receipt);
        Ok(())
    })
    .unwrap();
    assert_eq!(*receipts.borrow(), [Receipt::Deleted]);
    assert_eq!(backend.writes, [vec!["config", "delete", "mp010203"]]);
    let mut backend = Fake::new(conn.kind, "{}", "{}");
    remove(&mut backend, &conn, &|_| Ok(())).unwrap();
    assert!(backend.writes.is_empty());
}

#[test]
fn malformed_or_duplicate_backend_shapes_fail_without_echoing_private_input() {
    let conn = connection(Kind::Sftp);
    for before in [
        "",
        "[]",
        "null",
        r#"{"mp010203":null}"#,
        r#"{"mp010203":{"host":"owned-private-value","host":"other"}}"#,
        r#"{"mp010203":{},"mp010203":{}}"#,
    ] {
        let mut backend = Fake::new(conn.kind, before, "{}");
        let error = backend
            .save(&conn, None, Remote::new(), &RefCell::new(Vec::new()))
            .unwrap_err();
        assert!(!error.contains("owned-private-value"));
        assert!(backend.writes.is_empty());
    }
    let mut backend = Fake::new(conn.kind, "{}", "{}");
    backend.providers = r#"[["sftp",[]]]"#.into();
    assert!(
        backend
            .save(&conn, None, Remote::new(), &RefCell::new(Vec::new()))
            .is_err()
    );
    assert!(backend.writes.is_empty());
}

#[test]
fn successful_write_diagnostics_preserve_known_receipts_without_hiding_attention() {
    let conn = connection(Kind::Sftp);
    let after = dump(&conn, &[("host", "fixture.invalid")]);
    let mut backend = Fake::new(conn.kind, "{}", &after);
    backend.warning = Some("injected backend diagnostic".into());
    let receipts = RefCell::new(Vec::new());
    assert!(
        backend
            .save(&conn, None, Remote::new(), &receipts)
            .unwrap_err()
            .contains("injected backend diagnostic")
    );
    assert_eq!(*receipts.borrow(), [Receipt::Saved]);
}

#[test]
fn earlier_write_diagnostics_survive_a_later_continuation_failure() {
    let conn = connection(Kind::Sftp);
    let mut backend = Fake::new(conn.kind, "{}", "{}");
    backend.warning = Some("injected first-command warning".into());
    backend.replies = [
        r#"{"State":"owned-next","Error":"","Option":{"Name":"fixture","DefaultStr":"owned"}}"#
            .into(),
        "invalid owned continuation reply".into(),
    ]
    .into();
    let receipts = RefCell::new(Vec::new());
    let error = backend
        .save(&conn, None, Remote::new(), &receipts)
        .unwrap_err();
    assert!(error.contains("invalid configuration JSON"), "{error}");
    assert!(error.contains("injected first-command warning"), "{error}");
    assert_eq!(backend.writes.len(), 2);
    assert!(
        backend
            .writes
            .iter()
            .all(|args| args.get(1).is_none_or(|arg| arg != "delete"))
    );
    // Nothing was left under the fresh ID, so there was nothing to delete.
    assert_eq!(*receipts.borrow(), [Receipt::Unchanged]);
}

#[test]
fn exit_zero_listing_requires_directory_rows_and_keeps_saved_configuration_on_invalid_output() {
    let conn = connection(Kind::Sftp);
    let after = dump(&conn, &[("host", "fixture.invalid")]);
    for output in [
        "",
        "{}",
        "null",
        r#"[["owned-private-name","owned",true]]"#,
        r#"[{"Name":null,"Path":"owned","IsDir":true}]"#,
        r#"[{"Name":"owned-private-name","Path":"owned","IsDir":false}]"#,
        r#"[{"Name":"owned-private-name","Path":"owned","IsDir":true,"IsDir":false}]"#,
    ] {
        let mut backend = Fake::new(conn.kind, "{}", &after);
        backend.check_reply = output.into();
        let receipts = RefCell::new(Vec::new());
        let error = backend
            .save(&conn, None, Remote::new(), &receipts)
            .unwrap_err();
        assert!(error.contains("listing"), "{error}");
        assert!(!error.contains("owned-private-name"));
        assert_eq!(*receipts.borrow(), [Receipt::Saved]);
        assert_eq!(backend.writes.len(), 1);
    }
    let mut backend = Fake::new(conn.kind, "{}", &after);
    backend.check_reply = r#"[{"Name":"owned","Path":"owned","IsDir":true}]"#.into();
    backend
        .save(&conn, None, Remote::new(), &RefCell::new(Vec::new()))
        .unwrap();
}

#[test]
fn reconciliation_inspects_public_states_without_writes_or_secret_account_inferences() {
    let conn = connection(Kind::Sftp);
    let mut previous = conn.clone();
    previous.values.insert("host".into(), "old.invalid".into());
    let change = Change::Save {
        previous: Some(previous),
        connection: conn.clone(),
    };
    for (fields, saved, previous) in [
        (
            vec![
                ("host", "fixture.invalid"),
                ("pass", "owned-private-not-verified"),
            ],
            true,
            false,
        ),
        (vec![("host", "old.invalid")], false, true),
        (vec![("host", "foreign.invalid")], false, false),
    ] {
        let mut backend = Fake::new(conn.kind, &dump(&conn, &fields), "{}");
        let inspection = inspect(&mut backend, &change, &AtomicBool::new(false)).unwrap();
        assert_eq!(inspection.saved_fields_match, saved);
        assert_eq!(inspection.previous_fields_match, previous);
        assert!(!inspection.remote_absent);
        assert!(!inspection.confirms(Receipt::Unconfirmed));
        assert!(backend.writes.is_empty());
        assert!(backend.obscured.is_empty());
        assert!(!format!("{inspection:?}").contains("owned-private"));
    }
    let mut backend = Fake::new(conn.kind, "{}", "{}");
    backend.providers = "Provider lookup must not be needed to prove absence".into();
    let inspection = inspect(&mut backend, &change, &AtomicBool::new(false)).unwrap();
    assert!(inspection.confirms(Receipt::Deleted));
    assert!(backend.writes.is_empty());
}
