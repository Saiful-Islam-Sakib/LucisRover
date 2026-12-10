//! Feature state and non-rendering logic.

use crate::network::{self, Computer, NetError, ReadReport, Share};
use crate::session::NetPlace;
use lucis_rover_core::path as mpath;
use lucis_rover_core::path_draft::PathDraft;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) enum ServerState {
    Loading,
    Ready(Vec<Share>, Option<NetError>),
    Failed(NetError),
}

#[derive(Default)]
pub(crate) struct NetworkState {
    pub(crate) computers: Option<Vec<Computer>>,
    pub(super) scanning: bool,
    pub(super) scans: u32,
    pub(super) last_scan: Option<Instant>,
    pub(super) discovery_error: Option<String>,
    pub(super) servers: HashMap<String, ServerState>,
    pub(super) reads: super::reads::Reads,
    pub(super) connections: super::connections::Connections,
    pub(super) map: Option<MapDialog>,
    pub(super) place: Option<PlaceDialog>,
    pub(crate) disconnect_open: bool,
    pub(super) force: Option<(char, PathBuf, String)>,
}

impl NetworkState {
    pub(crate) fn modal_open(&self) -> bool {
        self.map.is_some() || self.place.is_some() || self.disconnect_open || self.force.is_some()
    }

    pub(super) fn found_computer(&mut self, computer: Computer) {
        let all = self.computers.get_or_insert_with(Vec::new);
        if !all
            .iter()
            .any(|other| network::same_computer(other, &computer))
        {
            all.push(computer);
            all.sort_by_key(|computer| computer.name.to_lowercase());
        }
    }

    pub(super) fn computers_loaded(&mut self, report: ReadReport<Computer>) {
        self.scanning = false;
        self.scans = self.scans.saturating_add(1);
        self.last_scan = Some(Instant::now());
        self.discovery_error = report.error.map(|error| error.message);
        if report.cancelled && self.discovery_error.is_none() {
            self.discovery_error =
                Some("Network discovery stopped before its list was complete.".into());
        }
        self.computers.get_or_insert_with(Vec::new);
        for computer in report.items {
            self.found_computer(computer);
        }
    }

    pub(super) fn shares_loaded(&mut self, server: String, report: ReadReport<Share>) {
        let error = report.error.or_else(|| {
            report.cancelled.then(|| NetError {
                code: 1223,
                message: "Share discovery stopped before its list was complete.".into(),
            })
        });
        let previous = self.servers.remove(&server.to_lowercase());
        let mut shares = report.items;
        if error.is_some()
            && let Some(ServerState::Ready(previous, _)) = previous
        {
            for share in previous {
                if !shares
                    .iter()
                    .any(|current| current.name.eq_ignore_ascii_case(&share.name))
                {
                    shares.push(share);
                }
            }
            shares.sort_by_key(|share| share.name.to_lowercase());
        }
        let state = match error {
            Some(error) if shares.is_empty() => ServerState::Failed(error),
            error => ServerState::Ready(shares, error),
        };
        self.servers.insert(server.to_lowercase(), state);
    }
}

pub(super) struct MapDialog {
    pub(super) letter: char,
    pub(super) letters: Vec<char>,
    pub(super) folder: PathDraft,
    pub(super) reconnect: bool,
    pub(super) other_credentials: bool,
    pub(super) error: Option<String>,
    pub(super) focus: bool,
}

pub(super) struct PlaceDialog {
    pub(super) edit: Option<usize>,
    pub(super) name: String,
    pub(super) address: PathDraft,
    pub(super) error: Option<String>,
    pub(super) focus: bool,
}

impl MapDialog {
    pub(super) fn remote(&self) -> Option<PathBuf> {
        network::remote_from_path(self.folder.value().as_ref())
    }
}

/// The address a saved location opens: a share or WebDAV folder, or an `ftp://` URL.
pub(crate) fn place_path(place: &NetPlace) -> Option<PathBuf> {
    if let Some(remote) = network::remote_from_path(&place.address) {
        return Some(remote);
    }
    match place.address.to_str() {
        Some(address) => mpath::resolve_input(address, None).ok(),
        None => Some(place.address.clone()),
    }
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

pub(super) fn valid_place(address: &Path) -> bool {
    network::remote_from_path(address).is_some()
        || address.to_str().is_some_and(|text| {
            let text = text.trim().trim_matches('"');
            !text.contains('\0')
                && (network::remote_from_input(text).is_some() || mpath::is_ftp(Path::new(text)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_place_name_edits_preserve_native_targets_and_address_edits_retarget_explicitly() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let native = PathBuf::from(OsString::from_wide(
            &r"\\?\UNC\owned\"
                .encode_utf16()
                .chain([0xd800, 46, 32])
                .collect::<Vec<_>>(),
        ));
        let mut dialog = PlaceDialog {
            edit: Some(0),
            name: "Original name".into(),
            address: native.clone().into(),
            error: None,
            focus: true,
        };
        dialog.name = "Renamed location".into();
        let saved = NetPlace {
            name: dialog.name.clone(),
            address: dialog.address.value().into_owned(),
        };
        assert!(valid_place(&saved.address));
        assert_eq!(place_path(&saved).unwrap().as_os_str(), native.as_os_str());

        let text = dialog.address.text().to_owned();
        let alias = PathBuf::from(&text);
        assert_ne!(native, alias);
        *dialog.address.text_mut() = format!("\"{text}\"");
        dialog.address.apply_edit();
        let edited = NetPlace {
            name: dialog.name.clone(),
            address: dialog.address.value().into_owned(),
        };
        assert!(valid_place(&edited.address));
        assert_eq!(place_path(&edited).unwrap().as_os_str(), alias.as_os_str());
    }

    #[test]
    fn ordinary_saved_place_json_and_entered_protocols_remain_compatible() {
        for (address, expected) in [
            (r"\\owned\share", r"\\owned\share"),
            ("https://owned/dav", r"\\owned@SSL\DavWWWRoot\dav"),
            ("ftp://owned/path", "ftp://owned/path"),
            (r#""\\owned\share""#, r"\\owned\share"),
        ] {
            let json = serde_json::json!({"name": "Owned location", "address": address});
            let place: NetPlace = serde_json::from_value(json.clone()).unwrap();
            assert!(valid_place(&place.address), "{address}");
            assert_eq!(place_path(&place).unwrap(), Path::new(expected));
            assert_eq!(serde_json::to_value(place).unwrap(), json);
        }
        for address in ["\\\\owned\\share\0alias", "ftp://owned\0alias"] {
            assert!(!valid_place(Path::new(address)));
            assert!(
                serde_json::from_value::<NetPlace>(
                    serde_json::json!({"name": "Invalid", "address": address})
                )
                .is_err()
            );
        }
        assert!(!valid_place(Path::new("https://owned/%00alias")));
    }

    #[test]
    fn selected_map_drafts_retain_native_roots_until_a_deliberate_text_edit() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let native = PathBuf::from(OsString::from_wide(
            &r"\\?\UNC\owned\"
                .encode_utf16()
                .chain([0xd800, 46, 32])
                .collect::<Vec<_>>(),
        ));
        let mut dialog = MapDialog {
            letter: 'Z',
            letters: vec!['Z'],
            folder: native.clone().into(),
            reconnect: true,
            other_credentials: false,
            error: None,
            focus: true,
        };
        assert_eq!(dialog.remote().unwrap().as_os_str(), native.as_os_str());
        let displayed = dialog.folder.text().to_owned();
        let alias = PathBuf::from(&displayed);
        assert_ne!(native, alias);
        *dialog.folder.text_mut() = format!("\"{displayed}\"");
        dialog.folder.apply_edit();
        assert_eq!(dialog.remote().unwrap().as_os_str(), alias.as_os_str());

        dialog.folder = PathBuf::from(r"\\owned\literal. ").into();
        assert_eq!(dialog.remote().unwrap(), Path::new(r"\\owned\literal. "));
        *dialog.folder.text_mut() = r#"  "https://owned/dav"  "#.into();
        dialog.folder.apply_edit();
        assert_eq!(
            dialog.remote().unwrap(),
            Path::new(r"\\owned@SSL\DavWWWRoot\dav")
        );
        *dialog.folder.text_mut() = "\\\\owned\\share\0alias".into();
        dialog.folder.apply_edit();
        assert!(dialog.remote().is_none());
    }

    #[test]
    fn partial_reads_retain_rows_and_never_report_failures_as_empty_success() {
        let mut state = NetworkState::default();
        let error = || NetError {
            code: 5,
            message: "injected network read failed".into(),
        };
        state.computers_loaded(ReadReport {
            items: vec![
                Computer {
                    name: "same".into(),
                    path: mpath::server_path("owned-a"),
                },
                Computer {
                    name: "same".into(),
                    path: mpath::server_path("owned-b"),
                },
                Computer {
                    name: "alias".into(),
                    path: mpath::server_path("OWNED-A"),
                },
            ],
            error: Some(error()),
            cancelled: false,
        });
        assert_eq!(state.computers.as_ref().unwrap().len(), 2);
        assert_eq!(
            state.discovery_error.as_deref(),
            Some("injected network read failed")
        );
        state.computers_loaded(ReadReport {
            cancelled: true,
            ..Default::default()
        });
        assert_eq!(state.computers.as_ref().unwrap().len(), 2);
        assert!(state.discovery_error.as_ref().unwrap().contains("stopped"));

        state.shares_loaded(
            "owned".into(),
            ReadReport {
                items: vec![Share {
                    name: "kept".into(),
                    remark: String::new(),
                    path: PathBuf::from(r"\\owned\kept"),
                    hidden: false,
                }],
                error: Some(error()),
                cancelled: false,
            },
        );
        let ServerState::Ready(shares, Some(error)) = &state.servers["owned"] else {
            panic!("partial shares were discarded")
        };
        assert_eq!(shares[0].name, "kept");
        assert!(error.needs_sign_in());
        state.shares_loaded(
            "other".into(),
            ReadReport {
                error: Some(NetError {
                    code: 53,
                    message: "not reachable".into(),
                }),
                ..Default::default()
            },
        );
        assert!(matches!(state.servers["other"], ServerState::Failed(_)));
        state.shares_loaded("empty".into(), ReadReport::default());
        assert!(
            matches!(&state.servers["empty"], ServerState::Ready(shares, None) if shares.is_empty())
        );
    }

    #[test]
    fn place_names_and_validation() {
        assert_eq!(default_place_name(r"\\nas\media\"), "media");
        assert_eq!(
            default_place_name("https://dav.example.com/"),
            "dav.example.com"
        );
        assert_eq!(default_place_name("ftp://files.example.com/pub"), "pub");
        assert!(valid_place(Path::new(r"\\nas\media")));
        assert!(valid_place(Path::new("https://x/dav")));
        assert!(valid_place(Path::new("ftp://x")));
        assert!(!valid_place(Path::new(r"\\nas")));
        assert!(!valid_place(Path::new(r"C:\Users")));
    }
}
