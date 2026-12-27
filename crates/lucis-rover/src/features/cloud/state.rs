//! Feature state and non-rendering logic.

use super::configuration::Configuration;
use crate::services::wake::Wake;

use crate::cloud::{self, Cloud, Conn, Kind, Status};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, atomic::AtomicBool},
};

pub(crate) struct CloudState {
    pub svc: Cloud,
    pub(super) discovery: cloud::Discovery,
    pub(super) mounts: cloud::Mounts,
    pub conns: Vec<Conn>,
    pub(super) load_error: Option<String>,
    pub(super) metadata: Option<cloud::Metadata>,
    pub(super) configuration: Configuration,
    pub(super) persistence_error: Option<String>,
    pub dialog: Option<CloudDialog>,
    pub(super) recovery_dialog: Option<RecoveryDialog>,
    /// Id of the connection waiting for "Remove?" confirmation.
    pub remove: Option<String>,
    /// Open this connection's drive in a side once it's connected.
    pub(super) open_when_ready: Option<(usize, String)>,
    /// Last seen statuses, to notice drives coming and going.
    pub(super) seen: HashMap<String, Status>,
    pub(super) connections_enabled: bool,
    /// "Start over" was clicked once and waits for confirmation.
    pub(super) confirm_start_over: bool,
}

impl CloudState {
    pub fn new(wake: &Wake) -> Self {
        Self::from_loaded(wake, cloud::load())
    }

    pub(super) fn from_loaded(wake: &Wake, loaded: Result<cloud::Metadata, String>) -> Self {
        let (conns, metadata, load_error) = match loaded {
            Ok(metadata) => (metadata.connections().to_vec(), Some(metadata), None),
            Err(error) => (Vec::new(), None, Some(error)),
        };
        Self {
            svc: Cloud::default(),
            discovery: cloud::Discovery::new(wake),
            mounts: cloud::Mounts::new(wake),
            conns,
            load_error,
            metadata,
            configuration: Configuration::default(),
            persistence_error: None,
            dialog: None,
            recovery_dialog: None,
            remove: None,
            open_when_ready: None,
            seen: HashMap::new(),
            connections_enabled: true,
            confirm_start_over: false,
        }
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.remove.is_some() || self.recovery_dialog.is_some()
    }

    pub(crate) fn tools(&self) -> &cloud::Tools {
        self.discovery.tools()
    }

    pub(crate) fn refresh_tools(&mut self) -> Result<(), String> {
        self.discovery.refresh()
    }

    pub(crate) fn tools_running(&self) -> bool {
        self.discovery.is_busy()
    }

    pub(crate) fn mounts_running(&self) -> bool {
        self.mounts.is_busy()
    }

    pub(crate) fn ensure_programs_can_close(&self, pids: &[u32]) -> Result<(), String> {
        self.mounts.ensure_programs_can_close(pids)
    }

    /// Closing: stops drives, or with `keep` leaves them running for the next launch.
    pub(crate) fn stop_mounts(&mut self, keep: bool) {
        self.mounts.begin_shutdown(keep);
    }

    pub(crate) fn mounts_block_close(&self, keep: bool) -> bool {
        self.mounts.blocks_close(keep)
    }

    pub(crate) fn can_force_disconnect(&self) -> bool {
        self.mounts.can_force_any()
    }

    pub(crate) fn force_disconnect_all(&mut self) {
        self.mounts.force_all();
    }

    pub(crate) fn disconnect_refused(&self) -> bool {
        self.mounts.disconnect_refused()
    }

    pub(crate) fn disconnect_problem(&self) -> Option<&str> {
        self.mounts.disconnect_problem()
    }

    pub(crate) fn disconnect_all_anyway(&mut self) {
        self.mounts.disconnect_all_anyway();
    }

    pub(super) fn status(&self, id: &str) -> Status {
        self.mounts.status(id)
    }

    pub(super) fn connect(
        &mut self,
        conn: Conn,
        startup: Option<Arc<AtomicBool>>,
    ) -> Result<(), String> {
        if !self.connections_enabled {
            return Err(
                "Cloud connections are disabled. Enable them in Settings › Appearance.".into(),
            );
        }
        self.metadata_ready()?;
        self.mounts.connect(&self.svc, conn, startup)
    }

    pub(super) fn get(&self, id: &str) -> Option<&Conn> {
        self.conns.iter().find(|c| c.id == id)
    }

    pub(super) fn metadata_ready(&self) -> Result<(), String> {
        self.configuration_admission()?;
        if self.snapshot_recovery_unresolved() {
            return Err("Snapshot recovery stopped. Review the retained files before changing or connecting cloud drives.".into());
        }
        match &self.load_error {
            Some(error) => Err(format!(
                "{error}\nRestore cloud.json and choose Retry before changing or connecting cloud drives."
            )),
            None => match &self.persistence_error {
                Some(error) => Err(format!(
                    "{error}\nRetry saving cloud connections before changing or connecting more drives."
                )),
                None => self
                    .metadata
                    .as_ref()
                    .ok_or_else(|| "Cloud metadata is unavailable.".to_owned())?
                    .ready(),
            },
        }
    }

    pub(super) fn save_metadata(&mut self) -> Result<(), String> {
        if self.snapshot_recovery_unresolved() {
            return Err(
                "Review the stopped snapshot recovery before saving cloud metadata.".into(),
            );
        }
        if self.snapshot_recovery_running() {
            return Err("Wait for cloud snapshot recovery before saving metadata.".into());
        }
        let result = match &mut self.metadata {
            Some(metadata) => metadata
                .save(&self.conns)
                .map_err(|error| format!("Couldn't save cloud connections: {error}")),
            None => {
                Err("Cloud metadata is unavailable; saved connections were not replaced.".into())
            }
        };
        self.persistence_error = result.as_ref().err().cloned();
        result
    }

    pub(crate) fn persistence_pending(&self) -> bool {
        self.snapshot_recovery_unresolved()
            || self.persistence_error.is_some()
            || self
                .metadata
                .as_ref()
                .is_some_and(cloud::Metadata::is_dirty)
    }

    pub(crate) fn persistence_error(&self) -> Option<&str> {
        self.persistence_error.as_deref()
    }

    pub(crate) fn retry_persistence(&mut self) -> Result<(), String> {
        if self.snapshot_recovery_unresolved() {
            return Err("Snapshot recovery requires a fresh review. Ordinary save Retry cannot acknowledge or replay its file transaction.".into());
        }
        if self.snapshot_recovery_applying()
            || self.snapshot_recovery_running() && self.persistence_pending()
        {
            return Err("Wait for cloud snapshot recovery before retrying metadata.".into());
        }
        let result = if self.persistence_pending() {
            if let Some(metadata) = &mut self.metadata
                && metadata.pending_change().is_some()
            {
                let result = metadata.retry_change_persistence().map_err(|error| {
                    format!("Couldn't save the retained cloud intent/receipt: {error}")
                });
                self.persistence_error = result.as_ref().err().cloned();
                result
            } else {
                self.save_metadata()
            }
        } else {
            Ok(())
        };
        if result.is_ok() {
            self.resume_cloud_connections_if_ready();
        }
        result
    }

    pub(super) fn recover_persistence(&mut self) -> Result<std::path::PathBuf, String> {
        if self.configuration_running() {
            return Err(
                "Wait for the accepted cloud request to finish before exporting recovery.".into(),
            );
        }
        if !self.persistence_pending() {
            return Err("There are no pending cloud changes to recover.".into());
        }
        let result = self
            .metadata
            .as_mut()
            .ok_or_else(|| "Cloud metadata is unavailable.".to_owned())?
            .recover(&self.conns)
            .map_err(|error| format!("Couldn't preserve cloud recovery: {error}"));
        self.persistence_error = result.as_ref().err().cloned();
        result
    }

    pub(super) fn recovery_path(&self) -> Option<&std::path::Path> {
        self.metadata.as_ref()?.recovery_path()
    }

    pub(super) fn pending_change(&self) -> Option<&cloud::ChangeRecord> {
        self.metadata.as_ref()?.pending_change()
    }

    pub(super) fn startup_connections(&self) -> Result<Vec<Conn>, String> {
        self.metadata_ready()?;
        Ok(if self.connections_enabled {
            self.conns.clone()
        } else {
            Vec::new()
        })
    }

    pub(crate) fn set_connections_enabled(&mut self, enabled: bool) {
        if self.connections_enabled == enabled {
            return;
        }
        self.connections_enabled = enabled;
        if enabled {
            self.resume_cloud_connections_if_ready();
        }
    }

    pub(crate) fn connections_enabled(&self) -> bool {
        self.connections_enabled
    }

    pub(super) fn reload(&mut self) -> Result<(), String> {
        self.reload_using(cloud::load)
    }

    /// Archives the unreadable cloud settings and loads an empty list; returns the folder with
    /// the copies.
    pub(super) fn start_over(&mut self) -> Result<std::path::PathBuf, String> {
        self.start_over_at(&cloud::settings_file()?)
    }

    fn start_over_at(&mut self, path: &std::path::Path) -> Result<std::path::PathBuf, String> {
        self.confirm_start_over = false;
        if self.load_error.is_none() {
            return Err("Cloud connections are already loaded; nothing was set aside.".into());
        }
        let folder = cloud::start_over(path)?;
        let path = path.to_path_buf();
        self.reload_using(|| cloud::Metadata::open(&path))?;
        Ok(folder)
    }

    fn reload_using(
        &mut self,
        load: impl FnOnce() -> Result<cloud::Metadata, String>,
    ) -> Result<(), String> {
        if self.load_error.is_none() {
            return Err("Cloud connections are already loaded; no live state was replaced.".into());
        }
        match load() {
            Ok(metadata) => {
                self.conns = metadata.connections().to_vec();
                self.metadata = Some(metadata);
                self.load_error = None;
                self.persistence_error = None;
                self.seen.clear();
                self.open_when_ready = None;
                Ok(())
            }
            Err(error) => {
                self.load_error = Some(error.clone());
                Err(error)
            }
        }
    }
}

pub(super) struct RecoveryDialog {
    pub review: cloud::RecoveryReview,
    pub choice: cloud::SnapshotChoice,
    pub unlink: bool,
}

pub(crate) struct CloudDialog {
    pub(super) picking: bool,
    pub(super) kind: Kind,
    pub(super) edit: Option<String>,
    pub(super) name: String,
    pub(super) values: BTreeMap<String, String>,
    pub(super) root: String,
    pub(super) letter: Option<char>,
    pub(super) letters: Vec<char>,
    /// Mount at a folder instead of a drive letter.
    pub(super) use_folder: bool,
    /// The folder as typed; empty means the default under `Cloud drives`.
    pub(super) folder: String,
    pub(super) automount: bool,
    pub(super) read_only: bool,
    pub(super) sign_in: bool,
    pub(super) error: Option<String>,
    /// The error has been scrolled into view once.
    pub(super) error_shown: bool,
    pub(super) focus: u8,
}

pub(crate) enum CloudAction {
    Reload,
    ShowSettings,
    AskStartOver,
    CancelStartOver,
    StartOver,
    RecheckTools,
    RetrySave,
    RecoverSave,
    ShowRecovery,
    Recheck,
    ResolveKnown,
    ReviewRecovery,
    Open(String),
    Connect(String),
    Disconnect(String),
    DisconnectAnyway(String),
    ForceDisconnect(String),
    Edit(String),
    Remove(String),
    Add,
}

pub(super) fn unique_name(base: &str, taken: &[String]) -> String {
    let base = base.split(" / ").next().unwrap_or(base).to_owned();
    if !taken.iter().any(|n| n.eq_ignore_ascii_case(&base)) {
        return base;
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)))
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "lucis-cloud-state-{:032x}",
                windows::core::GUID::new().unwrap().to_u128()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn path(&self) -> PathBuf {
            self.0.join(cloud::FILE)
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

    #[test]
    fn an_unreadable_file_with_no_recovery_can_be_set_aside_and_is_kept_as_a_copy() {
        let fixture = Fixture::new();
        fs::write(fixture.path(), b"{ not json").unwrap();
        let mut state =
            CloudState::from_loaded(&Wake::new(|_| {}), cloud::Metadata::open(&fixture.path()));
        assert!(state.load_error.is_some());
        let folder = state.start_over_at(&fixture.path()).unwrap();
        assert!(state.load_error.is_none() && state.conns.is_empty());
        let kept = fs::read_dir(&folder)
            .unwrap()
            .filter_map(|e| fs::read(e.unwrap().path()).ok())
            .any(|bytes| bytes == b"{ not json");
        assert!(kept, "the unreadable bytes must be archived, not lost");
        assert!(state.start_over_at(&fixture.path()).is_err());
    }

    #[test]
    fn failed_metadata_stays_blocked_until_explicit_successful_retry_without_losing_live_edits() {
        let mut state = CloudState::from_loaded(
            &Wake::new(|_| {}),
            Err("injected unreadable cloud metadata".into()),
        );
        assert!(state.metadata_ready().is_err());
        assert!(
            state
                .reload_using(|| Err("injected repeated read failure".into()))
                .is_err()
        );
        assert_eq!(
            state.load_error.as_deref(),
            Some("injected repeated read failure")
        );
        assert!(state.metadata_ready().is_err());
        let connection = Conn {
            id: "mp010203".into(),
            name: "Recovered".into(),
            kind: Kind::Sftp,
            values: BTreeMap::new(),
            root: String::new(),
            letter: None,
            folder: None,
            automount: false,
            read_only: false,
        };
        let fixture = Fixture::new();
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(std::slice::from_ref(&connection)).unwrap();
        state.reload_using(|| Ok(metadata)).unwrap();
        assert!(state.metadata_ready().is_ok());
        assert_eq!(state.conns, [connection]);
        state.conns[0].name = "Unsaved live edit".into();
        assert!(
            state
                .reload_using(|| panic!("Already loaded metadata must not be re-read"))
                .is_err()
        );
        assert_eq!(state.conns[0].name, "Unsaved live edit");
    }

    #[test]
    fn disabling_cloud_blocks_new_and_startup_connections_without_disconnects() {
        let fixture = Fixture::new();
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(&[]).unwrap();
        let mut state = CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata));
        state.set_connections_enabled(false);

        assert!(state.startup_connections().unwrap().is_empty());
        let connection = Conn {
            id: "mp010203".into(),
            name: "Retained".into(),
            kind: Kind::Sftp,
            values: BTreeMap::new(),
            root: String::new(),
            letter: Some('R'),
            folder: None,
            automount: true,
            read_only: false,
        };
        assert!(state.connect(connection, None).is_err());
        assert_eq!(state.status("mp010203"), Status::Off);
    }

    #[test]
    fn failed_metadata_saves_stay_visible_and_block_close_until_metadata_only_retry_succeeds() {
        let fixture = Fixture::new();
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(&[]).unwrap();
        let before = fs::read(fixture.path()).unwrap();
        let mut state = CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata));
        let connection = Conn {
            id: "mp010203".into(),
            name: "Retained unsaved connection".into(),
            kind: Kind::Sftp,
            values: BTreeMap::new(),
            root: String::new(),
            letter: None,
            folder: None,
            automount: true,
            read_only: false,
        };
        state.conns.push(connection.clone());
        {
            let _reader = lucis_rover_ops::osfs::open_snapshot(&fixture.path()).unwrap();
            assert!(state.save_metadata().is_err());
            assert!(state.persistence_pending());
            assert!(state.persistence_error().is_some());
            assert!(state.metadata_ready().is_err());
            assert!(state.retry_persistence().is_err());
            assert_eq!(state.conns.as_slice(), std::slice::from_ref(&connection));
            assert_eq!(fs::read(fixture.path()).unwrap(), before);
        }
        state.retry_persistence().unwrap();
        assert!(!state.persistence_pending());
        assert!(state.persistence_error().is_none());
        assert!(state.metadata_ready().is_ok());
        assert_eq!(
            cloud::Metadata::open(&fixture.path())
                .unwrap()
                .connections(),
            [connection]
        );
        assert_eq!(state.status("mp010203"), Status::Off);
    }

    #[test]
    fn recovery_preserves_conflicts_and_pauses_startup_without_bypassing_live_close_guards() {
        let fixture = Fixture::new();
        let connection = Conn {
            id: "mp010203".into(),
            name: "Original".into(),
            kind: Kind::Sftp,
            values: BTreeMap::new(),
            root: String::new(),
            letter: None,
            folder: None,
            automount: true,
            read_only: false,
        };
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(&[connection]).unwrap();
        let mut state = CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata));
        let mut external = cloud::Metadata::open(&fixture.path()).unwrap();
        let mut newer = state.conns.clone();
        newer[0].name = "External state".into();
        external.save(&newer).unwrap();
        let bytes = fs::read(fixture.path()).unwrap();
        state.conns[0].name = "Pending state".into();
        assert!(state.save_metadata().is_err());
        assert!(state.persistence_pending());
        assert!(state.startup_connections().is_err());

        let path = state.recover_persistence().unwrap();
        assert!(path.is_file());
        assert_eq!(state.recovery_path(), Some(path.as_path()));
        assert!(state.persistence_pending());
        assert!(state.persistence_error().is_none());
        assert!(state.metadata_ready().is_err());
        assert!(state.startup_connections().is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
        let restarted =
            CloudState::from_loaded(&Wake::new(|_| {}), cloud::Metadata::open(&fixture.path()));
        assert_eq!(restarted.conns[0].name, "Pending state");
        assert!(restarted.conns[0].automount);
        assert!(!restarted.persistence_pending());
        assert!(restarted.metadata_ready().is_err());
        assert!(restarted.startup_connections().is_err());
        assert_eq!(restarted.status("mp010203"), Status::Off);
        assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
    }

    #[test]
    fn failed_recovery_keeps_close_blocked_and_preserves_existing_recovery_bytes() {
        let fixture = Fixture::new();
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(&[]).unwrap();
        let mut state = CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata));
        fs::write(fixture.path(), b"externally corrupted primary").unwrap();
        assert!(state.save_metadata().is_err());
        let recovery = fixture.0.join("cloud.json.recovery.json");
        fs::write(&recovery, b"owned existing recovery bytes").unwrap();
        assert!(state.recover_persistence().is_err());
        assert!(state.persistence_pending());
        assert!(state.persistence_error().is_some());
        assert_eq!(
            fs::read(&recovery).unwrap(),
            b"owned existing recovery bytes"
        );
        assert_eq!(
            fs::read(fixture.path()).unwrap(),
            b"externally corrupted primary"
        );
        fs::remove_file(&recovery).unwrap();
        state.recover_persistence().unwrap();
        assert!(state.persistence_pending());
        assert!(state.startup_connections().is_err());
        let restarted =
            CloudState::from_loaded(&Wake::new(|_| {}), cloud::Metadata::open(&fixture.path()));
        assert!(restarted.load_error.is_none());
        assert!(
            restarted
                .metadata
                .as_ref()
                .unwrap()
                .recovery_warning()
                .is_some()
        );
        assert!(restarted.startup_connections().is_err());
        assert!(recovery.is_file());
        assert_eq!(
            fs::read(fixture.path()).unwrap(),
            b"externally corrupted primary"
        );
    }

    #[test]
    fn recovery_review_owns_admission_and_close_releases_read_leases_without_writing() {
        let fixture = Fixture::new();
        let mut metadata = cloud::Metadata::open(&fixture.path()).unwrap();
        metadata.save(&[]).unwrap();
        let original = fs::read(fixture.path()).unwrap();
        let mut state = CloudState::from_loaded(&Wake::new(|_| {}), Ok(metadata));
        state.review_recovery(&Wake::new(|_| {})).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.poll_configuration().is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(state.modal_open());
        assert!(state.configuration_running());
        assert!(state.configuration_admission().is_err());
        assert!(lucis_rover_ops::osfs::open_for_update(&fixture.path()).is_err());
        assert!(!state.persistence_pending());
        state.block_configuration();
        assert!(!state.modal_open());
        assert!(!state.configuration_running());
        assert!(state.configuration_admission().is_err());
        state.resume_configuration();
        assert!(state.configuration_admission().is_ok());
        drop(lucis_rover_ops::osfs::open_for_update(&fixture.path()).unwrap());
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }

    #[test]
    fn unique_names() {
        let taken = vec!["SFTP".to_owned(), "SFTP 2".to_owned()];
        assert_eq!(unique_name("SFTP / SSH", &taken), "SFTP 3");
        assert_eq!(unique_name("Dropbox", &taken), "Dropbox");
    }
}
