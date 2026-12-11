use super::{
    bookmarks::Bookmarks,
    session::{NetPlace, Session, SideState, Visit},
    settings::FolderView,
    tags::Tags,
};
use crate::features::{
    search_folders::state::SearchFolder,
    workspaces::state::{Layout, Workspaces, WsSide, WsTab},
};
use lucis_rover_ops::osfs;
use serde::de::DeserializeOwned;
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};

struct Fixture {
    root: PathBuf,
    paths: Vec<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-native-location-json-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        let names = [
            OsString::from("name\u{fffd}.rs"),
            OsString::from_wide(&[110, 97, 109, 101, 0xd800, 46, 114, 115]),
            OsString::from_wide(&[110, 97, 109, 101, 0xd801, 46, 114, 115]),
        ];
        let paths: Vec<_> = names.into_iter().map(|name| root.join(name)).collect();
        for (i, path) in paths.iter().enumerate() {
            osfs::write(path, format!("Owned location {i}")).unwrap();
        }
        Self { root, paths }
    }

    fn round_trip<T: DeserializeOwned>(&self, name: &str, json: &str) -> T {
        let path = self.root.join(name);
        osfs::write(&path, json).unwrap();
        serde_json::from_slice(&osfs::read(&path).unwrap()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for (i, path) in self.paths.iter().enumerate() {
            assert_eq!(
                osfs::read(path).unwrap(),
                format!("Owned location {i}").as_bytes()
            );
            osfs::remove_file(path).unwrap();
        }
        for name in [
            "session.json",
            "bookmarks.json",
            "workspaces.json",
            "search-folders.json",
            "tags.json",
        ] {
            if let Err(error) = osfs::remove_file(&self.root.join(name)) {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
            }
        }
        fs::remove_dir(&self.root).unwrap();
    }
}

#[test]
fn session_bookmarks_workspaces_and_searches_retain_native_locations_on_disk() {
    let fixture = Fixture::new();
    let session = Session {
        sides: vec![SideState {
            tabs: fixture.paths.clone(),
            active: 2,
            ..Default::default()
        }],
        favorites: fixture.paths.clone(),
        recent: fixture.paths.clone(),
        basket: fixture.paths.clone(),
        network_places: fixture
            .paths
            .iter()
            .map(|path| NetPlace {
                name: "Owned native share".into(),
                address: Path::new(r"\\owned").join(path.file_name().unwrap()),
            })
            .chain(std::iter::once(NetPlace {
                name: "Owned literal share".into(),
                address: Path::new(r"\\owned\literal. ").to_path_buf(),
            }))
            .collect(),
        visits: vec![Visit {
            path: fixture.paths[1].clone(),
            count: 4,
            last: 7,
        }],
        folder_views: vec![(
            fixture.paths[2].clone(),
            FolderView {
                sort: Default::default(),
                group: Default::default(),
                view: Default::default(),
            },
        )],
        version: Session::VERSION,
        ..Default::default()
    };
    let restored: Session = fixture.round_trip("session.json", &session.to_json().unwrap());
    assert_eq!(restored, session);
    for (restored, original) in restored.network_places.iter().zip(&session.network_places) {
        assert_eq!(
            crate::network_ui::place_path(restored).unwrap().as_os_str(),
            original.address.as_os_str()
        );
    }

    let mut bookmarks = Bookmarks {
        version: Bookmarks::VERSION,
        ..Default::default()
    };
    for path in &fixture.paths {
        bookmarks.add(path.clone());
    }
    let restored: Bookmarks = fixture.round_trip("bookmarks.json", &bookmarks.to_json().unwrap());
    assert_eq!(restored, bookmarks);

    let mut workspaces = Workspaces {
        version: Workspaces::VERSION,
        ..Default::default()
    };
    workspaces.add(
        "Owned native tabs",
        Layout {
            sides: vec![WsSide {
                tabs: fixture
                    .paths
                    .iter()
                    .map(|path| WsTab {
                        path: path.clone(),
                        view: None,
                        archive: None,
                    })
                    .collect(),
                active: 2,
            }],
            ..Default::default()
        },
    );
    let restored: Workspaces =
        fixture.round_trip("workspaces.json", &workspaces.to_json().unwrap());
    assert_eq!(restored, workspaces);

    let searches = vec![SearchFolder {
        name: "Native location".into(),
        folder: fixture.paths[1].clone(),
        query: "ext:rs".into(),
    }];
    let restored: Vec<SearchFolder> = fixture.round_trip(
        "search-folders.json",
        &serde_json::to_string_pretty(&searches).unwrap(),
    );
    assert_eq!(restored, searches);
}

#[test]
fn native_tags_do_not_replace_display_aliases_or_each_other_across_restart() {
    let fixture = Fixture::new();
    let mut tags = Tags::default();
    for (path, tag) in fixture.paths.iter().zip(["Red", "Green", "Blue"]) {
        tags.set(std::slice::from_ref(path), tag, true);
    }
    let restored: Tags =
        fixture.round_trip("tags.json", &serde_json::to_string_pretty(&tags).unwrap());
    let mut restored = Tags::normalized(restored).unwrap();
    for (path, expected) in fixture.paths.iter().zip(["Red", "Green", "Blue"]) {
        let labels: Vec<_> = restored
            .of(path)
            .into_iter()
            .map(|tag| tag.name.as_str())
            .collect();
        assert_eq!(labels, [expected]);
    }
    let nested = fixture.paths[1].join("child.txt");
    restored.set(std::slice::from_ref(&nested), "Red", true);
    let moved = fixture.root.join("moved");
    restored.moved(&fixture.paths[1], &moved);
    assert!(restored.has(&moved, "Green"));
    assert!(restored.has(&moved.join("child.txt"), "Red"));
    assert!(!restored.has(&fixture.paths[1], "Green"));
    assert!(!restored.has(&nested, "Red"));
    assert!(restored.has(&fixture.paths[0], "Red"));
    assert!(restored.has(&fixture.paths[2], "Blue"));
}

#[test]
fn ordinary_location_json_stays_string_based_and_invalid_nul_is_not_encoded_as_empty_success() {
    let path = PathBuf::from(r"C:\owned\ordinary");
    let session = Session {
        sides: vec![SideState {
            tabs: vec![path.clone()],
            ..Default::default()
        }],
        folder_views: vec![(
            path.clone(),
            FolderView {
                sort: Default::default(),
                group: Default::default(),
                view: Default::default(),
            },
        )],
        ..Default::default()
    };
    let json: serde_json::Value = serde_json::from_str(&session.to_json().unwrap()).unwrap();
    assert_eq!(json["sides"][0]["tabs"][0], path.to_str().unwrap());
    assert_eq!(json["folder_views"][0][0], path.to_str().unwrap());
    let invalid = Session {
        basket: vec![Path::new("invalid\0alias").to_path_buf()],
        ..Default::default()
    };
    assert!(invalid.to_json().is_err());
    let invalid_place = Session {
        network_places: vec![NetPlace {
            name: "Invalid address".into(),
            address: PathBuf::from("invalid\0alias"),
        }],
        ..Default::default()
    };
    assert!(invalid_place.to_json().is_err());
    let mut bookmarks = Bookmarks::default();
    bookmarks.add(PathBuf::from("invalid\0alias"));
    assert!(bookmarks.to_json().is_err());
}

#[test]
fn archive_session_and_workspace_locations_preserve_native_containers_and_validate_members() {
    use lucis_rover_core::provider::ArchiveLocation;
    let fixture = Fixture::new();
    let location = ArchiveLocation::root(fixture.paths[1].clone())
        .child("Docs")
        .unwrap();
    let session = Session {
        sides: vec![SideState {
            tabs: vec![fixture.root.clone()],
            archives: vec![Some(location.clone())],
            ..Default::default()
        }],
        ..Default::default()
    };
    let json = session.to_json().unwrap();
    let restored: Session = fixture.round_trip("session.json", &json);
    assert_eq!(restored.sides[0].archives[0], Some(location.clone()));
    assert_eq!(restored.sides[0].tabs[0], fixture.root);
    let workspace = Workspaces {
        previous: Some(Layout {
            sides: vec![WsSide {
                tabs: vec![WsTab {
                    path: fixture.root.clone(),
                    view: None,
                    archive: Some(location),
                }],
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let restored: Workspaces = fixture.round_trip("workspaces.json", &workspace.to_json().unwrap());
    assert_eq!(restored, workspace);
    for invalid in [
        "../escape",
        "/absolute",
        "C:/absolute",
        r"a\b",
        "a//b",
        "a\0b",
    ] {
        let mut malformed: serde_json::Value = serde_json::from_str(&json).unwrap();
        malformed["sides"][0]["archives"][0]["member"] = invalid.into();
        assert!(
            serde_json::from_value::<Session>(malformed).is_err(),
            "{invalid:?}"
        );
    }
    let mut unmatched = session;
    unmatched.sides[0].archives.push(None);
    assert!(unmatched.normalized().is_err());
}
