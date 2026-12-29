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

    fn kept_aside(&self) -> Vec<Vec<u8>> {
        fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(".damaged-"))
            .map(|path| osfs::read(&path).unwrap())
            .collect()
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
fn a_newer_version_file_is_reported_and_never_saved_over() {
    let fixture = Fixture::new();
    let bytes = br#"{"version":2,"text":"future state","unknown":[1,2,3]}"#;
    osfs::write(&fixture.path(), bytes).unwrap();
    let (mut owner, mut live) = fixture.load();
    assert!(owner.take_notice().unwrap().contains("newer"));
    live.text = "current unsaved edits".into();
    owner.capture(&live);
    owner.retry();
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.save_confirmed(&live).is_err());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), bytes);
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
fn a_failed_save_keeps_its_edits_and_the_next_save_merges_external_changes() {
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
    assert!(owner.take_notice().is_some());
    assert_eq!(osfs::read(&fixture.path()).unwrap(), original);
    drop(reader);
    owner.save(&wake());
    settle(&mut owner);
    assert_eq!(fixture.read(), live);
    assert!(!owner.pending() && owner.error().is_none());

    let external = br#"{"version":1,"text":"new external state"}"#;
    osfs::write(&fixture.path(), external).unwrap();
    live.text = "new local edits".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(owner.error().is_none());
    assert_eq!(
        fixture.read(),
        live,
        "the same value changed on both sides takes this save"
    );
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
    assert!(owner.error().is_none() && !owner.pending());
    assert_eq!(fixture.kept_aside(), vec![external.to_vec()]);
    let saved: Vec<SearchFolder> =
        serde_json::from_slice(&osfs::read(&fixture.path()).unwrap()).unwrap();
    assert_eq!(saved, live);
}

#[test]
fn advanced_saved_search_arrays_keep_flattened_filters_and_set_unsupported_input_aside() {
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
    assert!(!fallback.is_empty() && owner.error().is_none());
    assert!(owner.take_notice().unwrap().contains("last good copy"));
    assert!(fixture.kept_aside().contains(&unsupported.to_vec()));
}

#[test]
fn advanced_native_search_roots_survive_configuration_publication_and_set_invalid_paths_aside() {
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
    assert!(!fallback.is_empty() && owner.error().is_none());
    assert!(owner.take_notice().unwrap().contains("last good copy"));
    assert!(fixture.kept_aside().contains(&invalid.to_vec()));
}

#[test]
fn confirmed_writes_report_failures_and_do_not_republish_unchanged_models() {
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
    owner.save_confirmed(&live).unwrap();
    assert_eq!(fixture.read(), live);
    assert!(!owner.pending() && owner.error().is_none());
    let published = FileReference::open(&fixture.path()).unwrap();
    owner.save_confirmed(&live).unwrap();
    assert!(published.matches_path(&fixture.path()).unwrap());
}
#[test]
fn abandoning_a_failed_file_leaves_it_alone_and_stops_writing() {
    let fixture = Fixture::new();
    let (mut owner, mut live) = fixture.load();
    live.text = "first".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    owner.fail_for_test("disk full");

    owner.abandon();
    assert!(!owner.pending() && owner.error().is_none());
    live.text = "after closing began".into();
    owner.capture(&live);
    owner.save(&wake());
    settle(&mut owner);
    assert!(!owner.pending());
    assert_eq!(fixture.read().text, "first");
}
fn load_shared(fixture: &Fixture) -> (Configuration<Document>, Document) {
    fixture.load()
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
    let load = || Configuration::load(Some(&root.0), "model.json", 4096, Pair::default(), Ok);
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

/// Two windows load the same file, each changes it before either saves, then both save (the
/// second merges the first) and pick up each other's changes. Returns what each window shows
/// and what the file holds, as JSON.
fn two_windows_change<T>(
    lists: ItemKeys,
    base: T,
    first: impl FnOnce(&mut T),
    second: impl FnOnce(&mut T),
) -> [serde_json::Value; 3]
where
    T: Clone + PartialEq + DeserializeOwned + Serialize + Send + 'static,
{
    let fixture = Fixture::new();
    osfs::write(&fixture.path(), serde_json::to_vec(&base).unwrap()).unwrap();
    let load = || {
        let (owner, shown) =
            Configuration::load(Some(&fixture.0), "model.json", 1 << 20, base.clone(), Ok);
        (owner.merging_items(lists), shown)
    };
    let ((mut a, mut shown_a), (mut b, mut shown_b)) = (load(), load());
    first(&mut shown_a);
    second(&mut shown_b);
    a.capture(&shown_a);
    b.capture(&shown_b);
    for owner in [&mut a, &mut b] {
        owner.save(&wake());
        settle(owner);
        assert!(owner.error().is_none(), "{:?}", owner.error());
    }
    a.refresh();
    let shown_a = a
        .take_reloaded(&shown_a)
        .expect("the second window's save is loaded");
    let shown_b = b
        .take_reloaded(&shown_b)
        .expect("the first window's save is merged");
    let file: T = serde_json::from_slice(&osfs::read(&fixture.path()).unwrap()).unwrap();
    [shown_a, shown_b, file].map(|value| serde_json::to_value(value).unwrap())
}

fn all_same(values: [serde_json::Value; 3]) -> serde_json::Value {
    assert_eq!(values[0], values[1], "both windows show the same");
    assert_eq!(values[1], values[2], "and that is what was saved");
    values[0].clone()
}

#[test]
fn bookmarks_added_in_two_windows_before_either_saves_are_both_kept() {
    use crate::bookmarks::{Bookmark, Bookmarks};
    let mut base = Bookmarks::default();
    base.add(PathBuf::from(r"C:\Shared"));
    let merged = all_same(two_windows_change(
        Bookmarks::ITEMS,
        base,
        |b| {
            b.add(PathBuf::from(r"C:\First"));
        },
        |b| {
            b.add(PathBuf::from(r"C:\Second"));
        },
    ));
    let merged: Bookmarks = serde_json::from_value(merged).unwrap();
    let paths: Vec<_> = merged.items.iter().map(|b| b.path.clone()).collect();
    assert_eq!(
        paths,
        [r"C:\Shared", r"C:\Second", r"C:\First"].map(PathBuf::from)
    );

    // The same bookmark renamed in both: the later save wins; one per path.
    let mut base = Bookmarks::default();
    base.add(PathBuf::from(r"C:\Shared"));
    let rename = |name: &'static str| {
        move |b: &mut Bookmarks| {
            b.items[0] = Bookmark {
                name: name.into(),
                ..b.items[0].clone()
            }
        }
    };
    let merged = all_same(two_windows_change(
        Bookmarks::ITEMS,
        base,
        rename("first"),
        rename("second"),
    ));
    let merged: Bookmarks = serde_json::from_value(merged).unwrap();
    assert_eq!(merged.items.len(), 1);
    assert_eq!(merged.items[0].name, "second");
}

#[test]
fn tag_definitions_merge_by_name_and_tagged_files_by_path() {
    use crate::tags::Tags;
    let merged = all_same(two_windows_change(
        Tags::ITEMS,
        Tags::default(),
        |t| {
            t.create("Work", None);
            t.set(&[PathBuf::from(r"C:\a.txt")], "Red", true);
        },
        |t| {
            t.create("Home", None);
            t.delete("Gray");
            t.set(&[PathBuf::from(r"C:\b.txt")], "Blue", true);
        },
    ));
    let merged: Tags = serde_json::from_value(merged).unwrap();
    assert!(merged.def("Work").is_some() && merged.def("Home").is_some());
    assert!(
        merged.def("Gray").is_none(),
        "a removal on one side is kept"
    );
    assert!(merged.has(Path::new(r"C:\a.txt"), "Red"));
    assert!(merged.has(Path::new(r"C:\b.txt"), "Blue"));
}

#[test]
fn workspaces_merge_by_name() {
    use crate::features::workspaces::state::{Layout, Workspace, Workspaces};
    let add = |name: &'static str| {
        move |w: &mut Workspaces| {
            w.list.push(Workspace {
                name: name.into(),
                layout: Layout::default(),
            })
        }
    };
    let merged = all_same(two_windows_change(
        Workspaces::ITEMS,
        Workspaces::default(),
        add("First"),
        add("Second"),
    ));
    let names: Vec<_> = merged["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].clone())
        .collect();
    assert_eq!(names, ["Second", "First"]);
}

#[test]
fn search_folders_merge_by_name() {
    use crate::features::search_folders::state::{ITEMS, SearchFolder};
    let folder = |name: &str, query: &str| SearchFolder {
        name: name.into(),
        folder: PathBuf::from(r"C:\"),
        query: query.into(),
    };
    let merged = all_same(two_windows_change(
        ITEMS,
        vec![folder("Shared", "old")],
        |list| list.push(folder("First", "a")),
        |list| list[0].query = "new".into(),
    ));
    let merged: Vec<SearchFolder> = serde_json::from_value(merged).unwrap();
    assert_eq!(merged, [folder("Shared", "new"), folder("First", "a")]);
}

#[test]
fn saved_searches_merge_as_whole_items() {
    use crate::features::search::state::{SAVED_ITEMS, SavedSearch};
    let search = |label: &str| -> SavedSearch {
        serde_json::from_value(serde_json::json!({ "label": label })).unwrap()
    };
    let merged = all_same(two_windows_change(
        SAVED_ITEMS,
        vec![search("kept"), search("removed")],
        |list| list.push(search("first")),
        |list| {
            list.remove(1);
            list.push(search("second"));
        },
    ));
    let labels: Vec<_> = merged
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["label"].clone())
        .collect();
    assert_eq!(labels, ["kept", "second", "first"]);
}

#[test]
fn linux_mounts_merge_by_disk_and_partition() {
    use crate::features::storage::state::{LinuxMount, MOUNT_ITEMS};
    let mount = |partition: u32, writable: bool| -> LinuxMount {
        serde_json::from_value(serde_json::json!({
            "disk_number": 1, "disk_size": 100, "disk_serial": "S1",
            "partition_number": partition, "distro": "Ubuntu", "writable": writable
        }))
        .unwrap()
    };
    let merged = all_same(two_windows_change(
        MOUNT_ITEMS,
        vec![mount(1, false)],
        |list| list[0] = mount(1, true),
        |list| list.push(mount(2, false)),
    ));
    let merged: Vec<LinuxMount> = serde_json::from_value(merged).unwrap();
    assert_eq!(merged, [mount(1, true), mount(2, false)]);
}

#[test]
fn stores_not_opted_in_still_take_a_changed_list_whole() {
    let merged = all_same(two_windows_change(
        &[],
        vec!["shared".to_owned()],
        |tabs| tabs.push("first".into()),
        |tabs| tabs.push("second".into()),
    ));
    assert_eq!(merged, serde_json::json!(["shared", "second"]));
}
