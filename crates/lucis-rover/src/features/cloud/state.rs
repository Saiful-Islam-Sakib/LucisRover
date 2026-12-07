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
        let c = wake.clone();
        Self {
            svc: Cloud::new(Arc::new(move || c.request())),
            conns: cloud::load(),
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
    fn unique_names() {
        let taken = vec!["SFTP".to_owned(), "SFTP 2".to_owned()];
        assert_eq!(unique_name("SFTP / SSH", &taken), "SFTP 3");
        assert_eq!(unique_name("Dropbox", &taken), "Dropbox");
    }
}
