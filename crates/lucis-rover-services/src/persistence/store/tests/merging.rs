use super::*;

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Prefs {
    theme: String,
    zoom: u32,
}

fn open(fixture: &Fixture) -> (JsonStore<Prefs>, Option<String>) {
    JsonStore::open_recovering(&fixture.path(), 4096, Prefs::default()).unwrap()
}

fn names(fixture: &Fixture) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(&fixture.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn two_processes_saving_different_values_keep_both() {
    let fixture = Fixture::new();
    let (mut first, _) = open(&fixture);
    let (mut second, _) = open(&fixture);
    first.edit().unwrap().theme = "light".into();
    first.save().unwrap();

    second.edit().unwrap().zoom = 2;
    second.save().unwrap();
    assert!(second.take_reloaded());
    assert!(!second.take_reloaded());
    let expected = Prefs {
        theme: "light".into(),
        zoom: 2,
    };
    assert_eq!(second.value(), &expected);
    assert_eq!(open(&fixture).0.value(), &expected);
}

#[test]
fn the_same_value_saved_by_both_takes_the_later_save() {
    let fixture = Fixture::new();
    let (mut first, _) = open(&fixture);
    let (mut second, _) = open(&fixture);
    first.edit().unwrap().zoom = 3;
    first.save().unwrap();
    second.edit().unwrap().zoom = 4;
    second.save().unwrap();
    assert_eq!(open(&fixture).0.value().zoom, 4);
}

#[test]
fn refresh_loads_another_process_change_only_when_nothing_is_unsaved() {
    let fixture = Fixture::new();
    let (mut first, _) = open(&fixture);
    let (mut idle, _) = open(&fixture);
    assert!(!idle.refresh().unwrap());
    first.edit().unwrap().theme = "light".into();
    first.save().unwrap();

    assert!(idle.refresh().unwrap());
    assert!(idle.take_reloaded());
    assert_eq!(idle.value().theme, "light");
    assert!(!idle.refresh().unwrap());

    first.edit().unwrap().zoom = 5;
    first.save().unwrap();
    idle.edit().unwrap().theme = "mine".into();
    assert!(
        !idle.refresh().unwrap(),
        "unsaved edits wait for the merging save"
    );
    idle.save().unwrap();
    assert_eq!(
        open(&fixture).0.value(),
        &Prefs {
            theme: "mine".into(),
            zoom: 5
        }
    );
}

#[test]
fn a_damaged_file_is_kept_aside_and_the_last_good_copy_comes_back() {
    let fixture = Fixture::new();
    let (mut store, notice) = open(&fixture);
    assert!(notice.is_none());
    store.edit().unwrap().theme = "saved".into();
    store.save().unwrap();
    assert!(names(&fixture).contains(&"state.json.bak".to_owned()));
    osfs::write(&fixture.path(), b"{ broken").unwrap();

    let (mut store, notice) = open(&fixture);
    let notice = notice.unwrap();
    assert!(notice.contains("last good copy"), "{notice}");
    assert_eq!(store.value().theme, "saved");
    let damaged: Vec<_> = names(&fixture)
        .into_iter()
        .filter(|n| n.contains(".damaged-"))
        .collect();
    assert_eq!(damaged.len(), 1);
    assert_eq!(
        osfs::read(&fixture.0.join(&damaged[0])).unwrap(),
        b"{ broken"
    );
    assert!(store.is_dirty(), "the good copy is written back");
    store.save().unwrap();
    assert_eq!(open(&fixture).0.value().theme, "saved");
}

#[test]
fn a_damaged_file_without_a_good_copy_loads_the_defaults_and_is_kept() {
    let fixture = Fixture::new();
    osfs::write(&fixture.path(), b"not json").unwrap();
    let (store, notice) = open(&fixture);
    assert!(notice.unwrap().contains("defaults"));
    assert_eq!(store.value(), &Prefs::default());
    assert!(names(&fixture).iter().any(|n| n.contains(".damaged-")));
}

#[test]
fn a_file_damaged_by_another_writer_is_kept_aside_when_saving() {
    let fixture = Fixture::new();
    let (mut store, _) = open(&fixture);
    store.edit().unwrap().theme = "first".into();
    store.save().unwrap();
    osfs::write(&fixture.path(), b"garbage").unwrap();
    store.edit().unwrap().zoom = 9;
    store.save().unwrap();
    assert_eq!(
        open(&fixture).0.value(),
        &Prefs {
            theme: "first".into(),
            zoom: 9
        }
    );
    assert!(names(&fixture).iter().any(|n| n.contains(".damaged-")));
}

#[test]
fn a_leftover_recovery_file_is_kept_aside_and_saving_goes_on() {
    let fixture = Fixture::new();
    let (mut store, _) = open(&fixture);
    store.edit().unwrap().zoom = 1;
    store.save().unwrap();
    let leftover = fixture.0.join("state.json.recovery.json");
    osfs::write(&leftover, b"{}").unwrap();
    let (mut store, _) = open(&fixture);
    assert!(!leftover.exists());
    assert!(
        names(&fixture)
            .iter()
            .any(|n| n.contains(".recovery.json.kept-"))
    );
    store.edit().unwrap().zoom = 2;
    store.save().unwrap();
}

#[test]
fn edits_made_during_a_save_go_on_top_of_the_merged_value() {
    let base = Prefs {
        theme: "a".into(),
        zoom: 1,
    };
    let mine = Prefs {
        theme: "a".into(),
        zoom: 7,
    };
    let theirs = Prefs {
        theme: "b".into(),
        zoom: 1,
    };
    assert_eq!(
        merge_values(&base, &mine, &theirs, &[]).unwrap(),
        Prefs {
            theme: "b".into(),
            zoom: 7
        }
    );
}

#[test]
fn a_file_this_version_cant_read_is_kept_aside_not_merged() {
    let fixture = Fixture::new();
    let (mut store, _) = open(&fixture);
    store.edit().unwrap().zoom = 1;
    store.save().unwrap();
    let newer = br#"{"theme": 7, "future": true}"#;
    osfs::write(&fixture.path(), newer).unwrap();
    store.edit().unwrap().zoom = 2;
    store.save().unwrap();
    assert_eq!(open(&fixture).0.value().zoom, 2);
    let kept: Vec<_> = names(&fixture)
        .into_iter()
        .filter(|n| n.contains(".damaged-"))
        .collect();
    assert_eq!(osfs::read(&fixture.0.join(&kept[0])).unwrap(), newer);
}

#[test]
fn large_files_get_no_good_copy() {
    #[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Big {
        text: String,
    }
    let fixture = Fixture::new();
    let (mut store, _) =
        JsonStore::open_recovering(&fixture.path(), 4 << 20, Big::default()).unwrap();
    store.edit().unwrap().text = "x".repeat(GOOD_COPY_LIMIT + 1);
    store.save().unwrap();
    assert!(!names(&fixture).contains(&"state.json.bak".to_owned()));
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    path: String,
}

#[test]
fn opted_in_lists_keep_both_processes_items_and_other_lists_stay_whole() {
    #[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct File {
        items: Vec<Mark>,
        tabs: Vec<String>,
    }
    let fixture = Fixture::new();
    let open = || {
        JsonStore::open_recovering(&fixture.path(), 4096, File::default())
            .unwrap()
            .0
            .merging_items(&[("items", &["path"])])
    };
    let (mut first, mut second) = (open(), open());
    let mark = |path: &str| Mark { path: path.into() };
    first.edit().unwrap().items.push(mark("C:\\first"));
    first.edit().unwrap().tabs.push("first".into());
    first.save().unwrap();

    second.edit().unwrap().items.push(mark("C:\\second"));
    second.edit().unwrap().tabs.push("second".into());
    second.save().unwrap();
    let saved = open().value().clone();
    assert_eq!(saved.items, [mark("C:\\second"), mark("C:\\first")]);
    assert_eq!(saved.tabs, ["second"], "a list not opted in is taken whole");
}
