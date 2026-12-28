use super::*;
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, path::Path, thread, time::Duration};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-configuration-scheduling-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            lucis_rover_ops::osfs::remove_file(&entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn model<T>(root: &Path, name: &'static str, initial: T) -> Configuration<T>
where
    T: Clone + PartialEq + DeserializeOwned + Serialize + Send + 'static,
{
    Configuration::load(Some(root), name, 64 * 1024, initial, Ok).0
}

#[test]
fn scheduled_saves_never_publish_operation_state_without_its_explicit_confirmation() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let mut persistence = Persistence {
        settings: model(root, "settings.json", Settings::default()),
        bookmarks: model(root, "bookmarks.json", Bookmarks::default()),
        tags: model(root, "tags.json", Tags::default()),
        workspaces: model(root, "workspaces.json", Workspaces::default()),
        search_folders: model(root, "search-folders.json", Vec::new()),
        saved_searches: model(root, "saved-searches.json", Vec::new()),
        session: model(root, "session.json", Session::default()),
        journal: model(root, "journal.json", Journal::default()),
        queue: model(root, "queue.json", Vec::new()),
        linux_mounts: model(root, "linux-mounts.json", Vec::new()),
        last_save: Instant::now(),
        requested: true,
        hidden: Vec::new(),
    };
    let wake = Wake::new(|_| {});
    let deadline = Instant::now() + Duration::from_secs(5);
    while persistence.requested || persistence.busy() {
        assert!(persistence.poll(&wake).is_empty());
        assert!(
            Instant::now() < deadline,
            "Scheduled configuration did not finish"
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!persistence.failed() && persistence.pending());
    for name in [
        "settings.json",
        "bookmarks.json",
        "tags.json",
        "workspaces.json",
        "search-folders.json",
        "saved-searches.json",
        "session.json",
    ] {
        assert!(root.join(name).is_file(), "{name} was not saved");
    }
    assert!(!root.join("journal.json").exists());
    assert!(!root.join("queue.json").exists());
    assert!(!root.join("linux-mounts.json").exists());
    persistence
        .journal
        .save_confirmed(&Journal::default())
        .unwrap();
    persistence.queue.save_confirmed(&Vec::new()).unwrap();
    persistence
        .linux_mounts
        .save_confirmed(&Vec::new())
        .unwrap();
    assert!(!persistence.pending() && !persistence.failed());
    assert!(root.join("journal.json").is_file() && root.join("queue.json").is_file());
}

#[test]
fn closing_without_saving_is_offered_only_for_files_saved_on_schedule() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let mut persistence = Persistence {
        settings: model(root, "settings.json", Settings::default()),
        bookmarks: model(root, "bookmarks.json", Bookmarks::default()),
        tags: model(root, "tags.json", Tags::default()),
        workspaces: model(root, "workspaces.json", Workspaces::default()),
        search_folders: model(root, "search-folders.json", Vec::new()),
        saved_searches: model(root, "saved-searches.json", Vec::new()),
        session: model(root, "session.json", Session::default()),
        journal: model(root, "journal.json", Journal::default()),
        queue: model(root, "queue.json", Vec::new()),
        linux_mounts: model(root, "linux-mounts.json", Vec::new()),
        last_save: Instant::now(),
        requested: false,
        hidden: Vec::new(),
    };
    assert!(!persistence.can_close_without_saving());
    persistence.session.fail_for_test("changed outside");
    assert!(persistence.can_close_without_saving());
    persistence.journal.fail_for_test("disk full");
    assert!(
        !persistence.can_close_without_saving(),
        "undo history must not be dropped"
    );
    persistence.abandon_failed();
    assert!(persistence.session.error().is_none());
    assert!(persistence.journal.error().is_some());
}
