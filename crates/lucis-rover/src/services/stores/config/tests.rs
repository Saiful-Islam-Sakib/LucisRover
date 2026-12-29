use super::*;
use lucis_rover_ops::osfs;
use lucis_rover_platform::fs::FileReference;
use serde::Deserialize;
use std::{
    fs,
    sync::{Arc, Barrier, mpsc},
    thread,
    time::{Duration, Instant},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-configuration-owner-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> PathBuf {
        self.0.join("model.json")
    }

    fn load(&self) -> (Configuration<Document>, Document) {
        Configuration::load(
            Some(&self.0),
            "model.json",
            4096,
            Document::default(),
            Document::normalized,
        )
    }

    fn read(&self) -> Document {
        serde_json::from_slice(&osfs::read(&self.path()).unwrap()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            osfs::remove_file(&entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Document {
    version: u32,
    text: String,
}

impl Document {
    fn normalized(mut self) -> Result<Self, String> {
        check_version(self.version, 1)?;
        self.version = 1;
        Ok(self)
    }
}

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn settle<T>(owner: &mut Configuration<T>)
where
    T: Clone + PartialEq + DeserializeOwned + Serialize + Send + 'static,
{
    let deadline = Instant::now() + Duration::from_secs(5);
    while owner.busy() {
        owner.poll();
        assert!(Instant::now() < deadline, "Configuration task did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn corrupt_and_future_inputs_require_explicit_recovery_and_preserve_exact_originals() {
    for bytes in [
        b"not valid JSON".as_slice(),
        br#"{"version":2,"text":"future state","unknown":[1,2,3]}"#,
    ] {
        let fixture = Fixture::new();
        osfs::write(&fixture.path(), bytes).unwrap();
        let (mut owner, mut live) = fixture.load();
        assert!(owner.error().is_some() && owner.pending());
        live.text = "current unsaved edits".into();
        live.version = 1;
        owner.capture(&live);
        owner.retry();
        owner.save(&wake());
        assert!(!owner.busy());
        assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);

        owner.prepare_recovery(&live, &wake());
        settle(&mut owner);
        assert!(owner.reviewing() && owner.pending());
        assert!(osfs::write(&fixture.path(), b"cannot edit the reviewed object").is_err());
        owner.preserve_current(&live, &wake());
        settle(&mut owner);
        assert!(owner.error().is_none() && !owner.pending());
        assert_eq!(fixture.read(), live);
        assert!(
            owner
                .preserved()
                .iter()
                .any(|path| osfs::read(path).unwrap() == bytes)
        );
    }
}

#[test]
fn existing_recovery_cannot_be_bypassed_by_an_unchanged_primary_or_retry() {
    let fixture = Fixture::new();
    let original = br#"{"version":1,"text":"saved"}"#;
    let recovery = fixture.0.join("model.json.recovery.json");
    osfs::write(&fixture.path(), original).unwrap();
    osfs::write(&recovery, b"unreadable recovery JSON").unwrap();
    let (mut owner, live) = fixture.load();
    owner.capture(&live);
    owner.retry();
    owner.save(&wake());
    assert!(!owner.busy() && owner.pending());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    assert_eq!(osfs::read(&recovery).unwrap(), b"unreadable recovery JSON");
    owner.prepare_recovery(&live, &wake());
    settle(&mut owner);
    owner.preserve_current(&live, &wake());
    settle(&mut owner);
    assert!(owner.error().is_none() && !owner.pending());
    assert!(
        owner
            .preserved()
            .iter()
            .any(|path| osfs::read(path).unwrap() == original)
    );
    assert!(
        owner
            .preserved()
            .iter()
            .any(|path| osfs::read(path).unwrap() == b"unreadable recovery JSON")
    );
}

#[test]
fn queued_edits_wait_for_actual_exit_and_unchanged_captures_do_not_republish() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    live.text = "first".into();
    owner.capture(&live);
    let (entered, waiting) = mpsc::sync_channel(1);
    let release = Arc::new(Barrier::new(2));
    let held = release.clone();
    let held_wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-config-"))
        {
            entered.send(()).unwrap();
            held.wait();
        }
    });
    owner.save(&held_wake);
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(fixture.read().text, "first");
    live.text = "second".into();
    owner.capture(&live);
    owner.poll();
    assert!(owner.busy());
    assert_eq!(fixture.read().text, "first");
    release.wait();
    settle(&mut owner);
    assert!(owner.pending());
    owner.save(&wake());
    settle(&mut owner);
    assert_eq!(fixture.read(), live);
    assert!(!owner.pending());
    let original = FileReference::open(&fixture.path()).unwrap();
    let reader = osfs::open_snapshot(&fixture.path()).unwrap();
    owner.capture(&live);
    owner.save(&wake());
    assert!(!owner.busy() && !owner.pending());
    assert!(original.matches_path(&fixture.path()).unwrap());
    drop(reader);
}

#[test]
fn late_task_failure_retains_confirmed_publication_and_retry_only_acknowledges_it() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    live.text = "confirmed before wake failure".into();
    owner.capture(&live);
    let failing_wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-config-"))
        {
            panic!("owned late wake failure");
        }
    });
    owner.save(&failing_wake);
    settle(&mut owner);
    assert!(owner.error().unwrap().contains("owned late wake failure"));
    assert_eq!(fixture.read(), live);
    let published = FileReference::open(&fixture.path()).unwrap();
    owner.retry();
    owner.save(&wake());
    assert!(!owner.pending());
    assert!(published.matches_path(&fixture.path()).unwrap());
}

#[test]
fn changed_live_values_and_replaced_reviewed_files_require_a_fresh_review() {
    let fixture = Fixture::new();
    osfs::write(&fixture.path(), b"corrupt original").unwrap();
    let (mut owner, mut live) = fixture.load();
    live.version = 1;
    owner.prepare_recovery(&live, &wake());
    settle(&mut owner);
    live.text = "changed after review".into();
    owner.preserve_current(&live, &wake());
    assert!(!owner.busy() && !owner.reviewing());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), b"corrupt original");

    owner.prepare_recovery(&live, &wake());
    settle(&mut owner);
    let original = fixture.0.join("externally-moved.json");
    osfs::rename(&fixture.path(), &original).unwrap();
    osfs::write(&fixture.path(), b"external replacement").unwrap();
    owner.preserve_current(&live, &wake());
    settle(&mut owner);
    assert!(owner.error().is_some() && owner.pending());
    assert_eq!(
        osfs::read(&fixture.path()).unwrap(),
        b"external replacement"
    );
    assert_eq!(osfs::read(&original).unwrap(), b"corrupt original");
}

#[test]
fn unavailable_roots_and_encoding_errors_cannot_publish_empty_configuration() {
    let (mut absent, mut live) = Configuration::load(
        None,
        "model.json",
        4096,
        Document::default(),
        Document::normalized,
    );
    live.text = "not silently saved".into();
    absent.capture(&live);
    absent.retry();
    absent.save(&wake());
    assert!(absent.error().is_some() && absent.pending() && !absent.busy());
    assert!(absent.path().is_none());

    let fixture = Fixture::new();
    let (mut owner, mut session) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        4096,
        crate::session::Session::default(),
        crate::session::Session::normalized,
    );
    session.basket.push(PathBuf::from("invalid\0alias"));
    owner.capture(&session);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_some() && owner.pending());
    assert!(!fixture.path().exists());
    assert_eq!(owner.store.as_ref().unwrap().value().basket, session.basket);
}

#[test]
fn failed_publication_retains_live_edits_and_retry_cannot_overwrite_external_changes() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    owner.save(&wake());
    settle(&mut owner);
    let original = osfs::read(&fixture.path()).unwrap();
    let reader = osfs::open_snapshot(&fixture.path()).unwrap();
    live.text = "retained after publication failure".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_some() && owner.pending());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    drop(reader);
    owner.retry();
    owner.save(&wake());
    settle(&mut owner);
    assert_eq!(fixture.read(), live);
    assert!(!owner.pending());

    let external = br#"{"version":1,"text":"new external state"}"#;
    osfs::write(&fixture.path(), external).unwrap();
    live.text = "new local edits".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().unwrap().contains("changed"));
    owner.retry();
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.pending());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), external);
    assert_eq!(owner.store.as_ref().unwrap().value(), &live);
}

#[test]
fn saved_folder_array_publication_preserves_native_locations_and_existing_files() {
    use crate::features::search_folders::state::SearchFolder;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let fixture = Fixture::new();
    let native = fixture
        .0
        .join(OsString::from_wide(&[110, 97, 109, 101, 0xd800]));
    osfs::write(&native, b"owned native search location").unwrap();
    let original = vec![SearchFolder {
        name: "Owned search".into(),
        folder: native.clone(),
        query: "ext:rs".into(),
    }];
    osfs::write(
        &fixture.path(),
        serde_json::to_vec_pretty(&original).unwrap(),
    )
    .unwrap();
    let (mut owner, mut live) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        4096,
        Vec::<SearchFolder>::new(),
        Ok,
    );
    assert!(owner.error().is_none() && !owner.pending());
    assert_eq!(live, original);
    live[0].query = "ext:txt".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(!owner.pending());
    let bytes = osfs::read(&fixture.path()).unwrap();
    let restored: Vec<SearchFolder> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, live);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()
            .is_array()
    );
    assert_eq!(
        osfs::read(&native).unwrap(),
        b"owned native search location"
    );

    let external = b"corrupt saved folder input";
    osfs::write(&fixture.path(), external).unwrap();
    live[0].name = "Retained current edit".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_some() && owner.pending());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), external);
}

#[test]
fn advanced_saved_search_arrays_keep_flattened_filters_and_block_unsupported_input() {
    use crate::features::search::state::SavedSearch;

    let fixture = Fixture::new();
    let original = br#"[{"label":"Owned Rust","root":"C:\\owned\\search","name_pattern":"*.rs","regex":true,"date":"Week","size":"Tiny"}]"#;
    osfs::write(&fixture.path(), original).unwrap();
    let (mut owner, mut live) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        8192,
        Vec::<SavedSearch>::new(),
        Ok,
    );
    assert!(owner.error().is_none() && !owner.pending());
    let second = serde_json::from_slice(
        br#"{"label":"Owned text","root":"C:\\owned\\other","content_pattern":"needle","match_case":true}"#,
    )
    .unwrap();
    live.push(second);
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(!owner.pending());
    let bytes = osfs::read(&fixture.path()).unwrap();
    let restored: Vec<SavedSearch> = serde_json::from_slice(&bytes).unwrap();
    assert!(restored == live);
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(json.is_array());
    assert_eq!(json[0]["date"], "Week");
    assert_eq!(json[0]["name_pattern"], "*.rs");
    assert_eq!(json[1]["content_pattern"], "needle");
    assert!(json[0].get("form").is_none());
    drop(owner);

    let unsupported = br#"{"version":2,"searches":[]}"#;
    osfs::write(&fixture.path(), unsupported).unwrap();
    let (mut owner, fallback) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        8192,
        Vec::<SavedSearch>::new(),
        Ok,
    );
    assert!(fallback.is_empty() && owner.error().is_some());
    owner.capture(&live);
    owner.retry();
    owner.save(&wake());
    assert!(owner.pending() && !owner.busy());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), unsupported);
}

#[test]
fn advanced_native_search_roots_survive_configuration_publication_and_reject_invalid_paths() {
    use crate::features::search::state::SavedSearch;
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };

    let fixture = Fixture::new();
    let native = fixture.0.join(OsString::from_wide(&[0xd800]));
    osfs::write(&native, b"owned native search target").unwrap();
    let original: Vec<SavedSearch> = serde_json::from_value(serde_json::json!([{
        "label": "Native root",
        "root": { "windows_utf16": native.as_os_str().encode_wide().collect::<Vec<_>>() },
        "name_pattern": "*.rs"
    }]))
    .unwrap();
    osfs::write(&fixture.path(), serde_json::to_vec(&original).unwrap()).unwrap();
    let (mut owner, mut live) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        8192,
        Vec::<SavedSearch>::new(),
        Ok,
    );
    assert!(owner.error().is_none() && !owner.pending());
    assert!(live == original);
    live.push(
        serde_json::from_value(serde_json::json!({
            "label": "Other native filter",
            "root": { "windows_utf16": native.as_os_str().encode_wide().collect::<Vec<_>>() },
            "content_pattern": "needle"
        }))
        .unwrap(),
    );
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(!owner.pending() && owner.error().is_none());
    let restored: Vec<SavedSearch> =
        serde_json::from_slice(&osfs::read(&fixture.path()).unwrap()).unwrap();
    assert!(restored == live);
    assert_eq!(osfs::read(&native).unwrap(), b"owned native search target");
    drop(owner);

    let invalid = br#"[{"label":"Invalid","root":{"windows_utf16":[67,58,92,0]}}]"#;
    osfs::write(&fixture.path(), invalid).unwrap();
    let (mut owner, fallback) = Configuration::load(
        Some(&fixture.0),
        "model.json",
        8192,
        Vec::<SavedSearch>::new(),
        Ok,
    );
    assert!(fallback.is_empty() && owner.error().is_some());
    owner.capture(&live);
    owner.retry();
    owner.save(&wake());
    assert!(owner.pending() && !owner.busy());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), invalid);
}

#[test]
fn confirmed_writes_retain_errors_until_retry_and_do_not_republish_unchanged_models() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    owner.save_confirmed(&live).unwrap();
    let original = osfs::read(&fixture.path()).unwrap();
    let reader = osfs::open_snapshot(&fixture.path()).unwrap();
    live.text = "retained checkpoint".into();
    assert!(owner.save_confirmed(&live).is_err());
    assert!(owner.pending() && owner.error().is_some() && !owner.busy());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    drop(reader);
    assert!(owner.save_confirmed(&live).is_err());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    owner.retry();
    owner.save_confirmed(&live).unwrap();
    assert_eq!(fixture.read(), live);
    assert!(!owner.pending());
    let published = FileReference::open(&fixture.path()).unwrap();
    owner.save_confirmed(&live).unwrap();
    assert!(published.matches_path(&fixture.path()).unwrap());
}

#[test]
fn closing_without_saving_leaves_a_newer_file_alone_and_stops_writing() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    live.text = "first".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    // Another window saves its own version.
    let newer = Document {
        version: 1,
        text: "the other window".into(),
    };
    osfs::write(&fixture.path(), serde_json::to_vec(&newer).unwrap()).unwrap();
    live.text = "this window".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_some() && owner.pending());

    owner.abandon();
    assert!(!owner.pending() && owner.error().is_none());
    live.text = "after closing began".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(!owner.pending());
    assert_eq!(fixture.read(), newer);
}

fn load_shared(fixture: &Fixture) -> (Configuration<Document>, Document) {
    Configuration::load_shared(
        Some(&fixture.0),
        "model.json",
        4096,
        Document::default(),
        Document::normalized,
    )
}

fn save(owner: &mut Configuration<Document>, value: &Document) {
    owner.capture(value);
    owner.save(&wake());
    settle(owner);
    assert!(owner.error().is_none(), "{:?}", owner.error());
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Pair {
    left: String,
    right: String,
}

#[test]
fn shared_windows_merge_saves_and_show_each_other_changes() {
    let fixture = Fixture::new();
    let (mut first, _) = load_shared(&fixture);
    save(
        &mut first,
        &Document {
            version: 1,
            text: String::new(),
        },
    );
    let (mut second, mut shown) = load_shared(&fixture);
    save(
        &mut first,
        &Document {
            version: 1,
            text: "first".into(),
        },
    );

    second.refresh();
    let current = shown.clone();
    shown = second
        .take_reloaded(&current)
        .expect("the other window's save is loaded");
    assert_eq!(shown.text, "first");
    assert!(second.take_reloaded(&shown).is_none());
    assert_eq!(fixture.read().text, "first");
}

#[test]
fn a_change_made_while_adopting_is_kept_on_top() {
    let root = Fixture::new();
    let load =
        || Configuration::load_shared(Some(&root.0), "model.json", 4096, Pair::default(), Ok);
    let (mut first, _) = load();
    first.save(&wake());
    settle(&mut first);
    let (mut second, given) = load();
    let theirs = Pair {
        left: "theirs".into(),
        ..Pair::default()
    };
    first.capture(&theirs);
    first.save(&wake());
    settle(&mut first);

    second.refresh();
    let mut current = given.clone();
    current.right = "mine, not captured yet".into();
    let shown = second.take_reloaded(&current).unwrap();
    assert_eq!(
        shown,
        Pair {
            left: "theirs".into(),
            right: "mine, not captured yet".into()
        }
    );
    second.save(&wake());
    settle(&mut second);
    let saved: Pair =
        serde_json::from_slice(&osfs::read(&root.0.join("model.json")).unwrap()).unwrap();
    assert_eq!(saved, shown);
}

#[test]
fn a_damaged_shared_file_is_a_notice_not_a_block() {
    let fixture = Fixture::new();
    osfs::write(&fixture.path(), b"{ damaged").unwrap();
    let (mut owner, value) = load_shared(&fixture);
    assert_eq!(value.text, "");
    assert!(owner.error().is_none());
    assert!(
        owner
            .take_notice()
            .unwrap()
            .contains("damaged file was kept")
    );
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_none());
    assert!(fixture.path().exists());
}

#[test]
fn a_busy_lock_leaves_the_shared_change_unsaved_for_the_next_try() {
    let fixture = Fixture::new();
    let (mut owner, _) = load_shared(&fixture);
    owner.capture(&Document {
        version: 1,
        text: "later".into(),
    });
    let lock = lucis_rover_services::persistence::lock_directory_writes(&fixture.0).unwrap();
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_none());
    assert!(owner.pending());
    drop(lock);
    owner.save(&wake());
    settle(&mut owner);
    assert_eq!(fixture.read().text, "later");
}
