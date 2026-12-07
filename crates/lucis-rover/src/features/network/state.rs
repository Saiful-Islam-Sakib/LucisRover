//! Feature state and non-rendering logic.

use crate::network::{self, Computer, NetError, Share};
use crate::session::NetPlace;
use lucis_rover_core::path as mpath;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

pub(crate) enum NetMsg {
    Found(Computer),
    Computers(Vec<Computer>),
    Shares(String, Result<Vec<Share>, NetError>),
    SignedIn(PathBuf, Result<(), NetError>),
    Mapped(char, String, Result<(), NetError>),
    Disconnected(char, Result<(), NetError>),
}

pub(super) enum ServerState {
    Loading,
    Ready(Vec<Share>),
    Failed(NetError),
}

#[derive(Default)]
pub(crate) struct NetworkState {
    pub(crate) computers: Option<Vec<Computer>>,
    pub(super) scanning: bool,
    pub(super) scans: u32,
    pub(super) last_scan: Option<Instant>,
    pub(super) servers: HashMap<String, ServerState>,
    pub(super) map: Option<MapDialog>,
    pub(super) place: Option<PlaceDialog>,
    pub(crate) disconnect_open: bool,
    pub(super) force: Option<(char, String)>,
    /// What's waiting on Windows (a sign-in or connection), shown with a spinner.
    pub(super) busy: Option<String>,
}

impl NetworkState {
    pub(crate) fn modal_open(&self) -> bool {
        self.map.is_some() || self.place.is_some() || self.disconnect_open || self.force.is_some()
    }
}

pub(super) struct MapDialog {
    pub(super) letter: char,
    pub(super) letters: Vec<char>,
    pub(super) folder: String,
    pub(super) reconnect: bool,
    pub(super) other_credentials: bool,
    pub(super) error: Option<String>,
    pub(super) focus: bool,
}

pub(super) struct PlaceDialog {
    pub(super) edit: Option<usize>,
    pub(super) name: String,
    pub(super) address: String,
    pub(super) error: Option<String>,
    pub(super) focus: bool,
}

/// The address a saved location opens: a share or WebDAV folder, or an `ftp://` URL.
pub(crate) fn place_path(place: &NetPlace) -> Option<PathBuf> {
    mpath::resolve_input(&place.address, None).ok()
}

/// A name for a new location: the last folder of the address, or its host.
pub(super) fn default_place_name(address: &str) -> String {
    let a = address.trim().trim_matches('"');
    let a = a
        .split_once("://")
        .map_or(a, |(_, rest)| rest)
        .trim_start_matches(['\\', '/']);
    a.rsplit(['\\', '/'])
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("DavWWWRoot"))
        .unwrap_or(a)
        .to_owned()
}

pub(super) fn valid_place(address: &str) -> bool {
    network::remote_from_input(address).is_some() || mpath::is_ftp(Path::new(address.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_names_and_validation() {
        assert_eq!(default_place_name(r"\\nas\media\"), "media");
        assert_eq!(
            default_place_name("https://dav.example.com/"),
            "dav.example.com"
        );
        assert_eq!(default_place_name("ftp://files.example.com/pub"), "pub");
        assert!(valid_place(r"\\nas\media"));
        assert!(valid_place("https://x/dav"));
        assert!(valid_place("ftp://x"));
        assert!(!valid_place(r"\\nas"));
        assert!(!valid_place(r"C:\Users"));
    }
}
