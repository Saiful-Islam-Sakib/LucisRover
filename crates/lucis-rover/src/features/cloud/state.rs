//! Feature state and non-rendering logic.

use crate::services::wake::Wake;

use crate::cloud::{self, Cloud, Conn, Kind, Status, Task};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

pub(crate) struct CloudState {
    pub svc: Cloud,
    pub conns: Vec<Conn>,
    pub(super) load_error: Option<String>,
    pub dialog: Option<CloudDialog>,
    /// Id of the connection waiting for "Remove?" confirmation.
    pub remove: Option<String>,
    pub install: Option<Arc<Task>>,
    pub install_error: Option<String>,
    /// Open this connection's drive in a side once it's connected.
    pub(super) open_when_ready: Option<(usize, String)>,
    /// Last seen statuses, to notice drives coming and going.
    pub(super) seen: HashMap<String, Status>,
}

impl CloudState {
    pub fn new(wake: &Wake) -> Self {
        Self::from_loaded(wake, cloud::load())
    }

    fn from_loaded(wake: &Wake, loaded: Result<Vec<Conn>, String>) -> Self {
        let c = wake.clone();
        let (conns, load_error) = match loaded {
            Ok(conns) => (conns, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        Self {
            svc: Cloud::new(Arc::new(move || c.request())),
            conns,
            load_error,
            dialog: None,
            remove: None,
            install: None,
            install_error: None,
            open_when_ready: None,
            seen: HashMap::new(),
        }
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.remove.is_some()
    }

    pub(super) fn get(&self, id: &str) -> Option<&Conn> {
        self.conns.iter().find(|c| c.id == id)
    }

    pub(super) fn metadata_ready(&self) -> Result<(), String> {
        match &self.load_error {
            Some(error) => Err(format!(
                "{error}\nRestore cloud.json and choose Retry before changing or connecting cloud drives."
            )),
            None => Ok(()),
        }
    }

    pub(super) fn reload(&mut self) -> Result<(), String> {
        self.reload_using(cloud::load)
    }

    fn reload_using(
        &mut self,
        load: impl FnOnce() -> Result<Vec<Conn>, String>,
    ) -> Result<(), String> {
        if self.load_error.is_none() {
            return Err("Cloud connections are already loaded; no live state was replaced.".into());
        }
        match load() {
            Ok(conns) => {
                self.conns = conns;
                self.load_error = None;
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

pub(crate) struct CloudDialog {
    pub(super) picking: bool,
    pub(super) kind: Kind,
    pub(super) edit: Option<String>,
    pub(super) name: String,
    pub(super) values: BTreeMap<String, String>,
    pub(super) root: String,
    pub(super) letter: Option<char>,
    pub(super) letters: Vec<char>,
    pub(super) automount: bool,
    pub(super) read_only: bool,
    pub(super) sign_in: bool,
    pub(super) task: Option<Arc<Task>>,
    pub(super) pending: Option<Conn>,
    pub(super) error: Option<String>,
    /// The error has been scrolled into view once.
    pub(super) error_shown: bool,
    pub(super) focus: u8,
}

pub(crate) enum CloudAction {
    Reload,
    Open(String),
    Connect(String),
    Disconnect(String),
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
            automount: false,
            read_only: false,
        };
        state.reload_using(|| Ok(vec![connection.clone()])).unwrap();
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
    fn unique_names() {
        let taken = vec!["SFTP".to_owned(), "SFTP 2".to_owned()];
        assert_eq!(unique_name("SFTP / SSH", &taken), "SFTP 3");
        assert_eq!(unique_name("Dropbox", &taken), "Dropbox");
    }
}
