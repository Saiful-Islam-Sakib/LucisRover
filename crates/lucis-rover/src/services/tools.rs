//! Third-party programs some features rely on: detection, versions, and installing or updating
//! them with winget (rclone selfupdate for the copy we ship, `wsl --update` for WSL).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

mod everything;
mod install;
mod management;
mod owner;
mod queries;
mod rclone;
mod reads;
mod updates;
pub(crate) use everything::Status as EverythingStatus;
pub(crate) use lucis_rover_services::capabilities::Presence;
pub use owner::{Action, Components};
pub use updates::CheckOutput;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Comp {
    Rclone,
    WinFsp,
    Everything,
    Git,
    Wsl,
}

impl Comp {
    pub const CLOUD: [Comp; 2] = [Comp::Rclone, Comp::WinFsp];

    pub const ALL: [Comp; 5] = [
        Comp::Rclone,
        Comp::WinFsp,
        Comp::Everything,
        Comp::Git,
        Comp::Wsl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Comp::Rclone => "rclone",
            Comp::WinFsp => "WinFsp",
            Comp::Everything => "Everything",
            Comp::Git => "Git",
            Comp::Wsl => "Windows Subsystem for Linux",
        }
    }

    /// What the app uses it for.
    pub fn purpose(self) -> &'static str {
        match self {
            Comp::Rclone => "Cloud connections: Google Drive, OneDrive, Dropbox, S3, SFTP and more",
            Comp::WinFsp => "Shows cloud connections as drive letters (used with rclone)",
            Comp::Everything => "Instant whole-PC file name search, when it's running",
            Comp::Git => "Git status badges and the branch in the status bar",
            Comp::Wsl => "Linux files in the sidebar and mounting Linux (ext4, Btrfs) partitions",
        }
    }

    pub fn winget_id(self) -> Option<&'static str> {
        match self {
            Comp::Rclone => Some("Rclone.Rclone"),
            Comp::WinFsp => Some("WinFsp.WinFsp"),
            Comp::Everything => Some("voidtools.Everything"),
            Comp::Git => Some("Git.Git"),
            Comp::Wsl => None,
        }
    }

    /// Installing asks for administrator rights.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Comp::WinFsp | Comp::Wsl | Comp::Git | Comp::Everything
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// The copy shipped with or installed into the app-managed `tools` folder.
    pub bundled: bool,
    pub error: Option<String>,
}

pub(crate) fn presence(info: Option<&Info>, detection_complete: bool) -> Presence {
    match info {
        Some(info) if info.path.is_some() => Presence::Installed,
        Some(info) if let Some(error) = &info.error => Presence::Failed(error.clone()),
        Some(_) | None if detection_complete => Presence::Missing,
        Some(_) | None => Presence::Unknown,
    }
}

pub(crate) fn ready(state: &State, component: Comp) -> bool {
    matches!(
        presence(state.info.get(&component), state.detected),
        Presence::Installed
    )
}

#[cfg(test)]
mod presence_tests {
    use super::*;

    #[test]
    fn presence_keeps_missing_unknown_and_probe_errors_distinct() {
        assert_eq!(presence(None, false), Presence::Unknown);
        assert_eq!(presence(None, true), Presence::Missing);
        assert_eq!(
            presence(
                Some(&Info {
                    error: Some("registry unavailable".into()),
                    ..Info::default()
                }),
                true
            ),
            Presence::Failed("registry unavailable".into())
        );
    }

    #[test]
    fn failed_version_read_does_not_turn_a_known_executable_into_missing() {
        assert_eq!(
            presence(
                Some(&Info {
                    path: Some(PathBuf::from("git.exe")),
                    error: Some("version query failed".into()),
                    ..Info::default()
                }),
                true
            ),
            Presence::Installed
        );
    }

    #[test]
    fn feature_readiness_requires_a_detected_installed_component() {
        let mut state = State::default();
        assert!(!ready(&state, Comp::Git));
        state.detected = true;
        assert!(!ready(&state, Comp::Git));
        state.info.insert(
            Comp::Git,
            Info {
                path: Some(PathBuf::from("git.exe")),
                ..Info::default()
            },
        );
        assert!(ready(&state, Comp::Git));
    }
}

impl Info {
    pub fn installed(&self) -> bool {
        self.path.is_some()
    }
}

#[derive(Default)]
pub struct State {
    pub info: HashMap<Comp, Info>,
    /// Newer versions found by the last check.
    pub available: HashMap<Comp, String>,
    pub detected: bool,
    pub checked_updates: bool,
    pub checked: HashSet<Comp>,
    pub check_output: Vec<CheckOutput>,
    pub long_paths: Option<Result<bool, String>>,
    pub windows_search: Option<Result<bool, String>>,
    pub detection_requested: bool,
    pub requests_blocked: bool,
    /// What's running now, e.g. "Installing Git…".
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
    pub installation_result: Option<Result<String, String>>,
}

impl State {
    fn apply_check(&mut self, report: updates::UpdateCheck) -> Result<String, String> {
        let message = report.message();
        for comp in &report.checked {
            self.available.remove(comp);
        }
        self.checked_updates = report.errors.is_empty();
        self.available.extend(report.available);
        self.checked = report.checked;
        self.check_output = report.output;
        message
    }

    fn apply_detection(&mut self, info: HashMap<Comp, Info>) {
        for comp in Comp::ALL {
            let before = self.info.get(&comp);
            let after = info.get(&comp);
            let target_changed =
                before.map(|i| (&i.path, i.bundled)) != after.map(|i| (&i.path, i.bundled));
            let version_changed = before
                .and_then(|i| i.version.as_ref())
                .zip(after.and_then(|i| i.version.as_ref()))
                .is_some_and(|(before, after)| before != after);
            if target_changed || version_changed {
                self.invalidate(comp, true);
            } else if after.is_some_and(|i| i.error.is_some()) {
                self.invalidate(comp, false);
            }
        }
        self.info = info;
        self.detected = true;
    }

    fn invalidate(&mut self, comp: Comp, remove_offer: bool) {
        if remove_offer {
            self.available.remove(&comp);
        }
        self.checked.remove(&comp);
        self.checked_updates = false;
    }
}

// ---- detection -------------------------------------------------------------------------

/// The `tools` folder shipped with the app: next to the exe, or two levels up when the exe
/// runs from a versioned `app\<version>` folder.
pub fn bundled_dir() -> Option<PathBuf> {
    crate::platform::dirs::AppDirs::bundled_tools()
}

pub(crate) fn managed_tools_dir() -> Option<PathBuf> {
    crate::platform::dirs::AppDirs::discover()
        .cache
        .map(|dir| dir.join("tools"))
}

pub fn bundled(name: &str) -> Option<PathBuf> {
    [bundled_dir(), managed_tools_dir()]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(name))
        .find(|path| lucis_rover_ops::osfs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
        .map(|p| lucis_rover_ops::osfs::os_path(&p).into_owned())
}

fn detect_all(cancel: Option<&AtomicBool>) -> HashMap<Comp, Info> {
    let mut info = HashMap::new();
    for comp in Comp::ALL {
        if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
            break;
        }
        let value = detect(comp, cancel);
        if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
            break;
        }
        info.insert(comp, value);
    }
    info
}

fn detect(c: Comp, cancel: Option<&AtomicBool>) -> Info {
    match c {
        Comp::Rclone => {
            let path = crate::cloud::find_rclone();
            let bundled = path.is_some() && path == bundled("rclone.exe");
            reads::command_info(path, bundled, &["version"], reads::rclone_version, cancel)
        }
        Comp::WinFsp => {
            let path = crate::cloud::winfsp_dll();
            reads::file_info(path)
        }
        Comp::Everything => {
            let path = everything_exe();
            reads::file_info(path)
        }
        Comp::Git => {
            let path = find_on_path("git.exe").or_else(|| {
                Some(PathBuf::from(r"C:\Program Files\Git\cmd\git.exe")).filter(|p| p.is_file())
            });
            reads::command_info(path, false, &["--version"], reads::git_version, cancel)
        }
        Comp::Wsl => {
            // The inbox wsl.exe exists even when WSL isn't installed; --version only works on
            // the Store/MSI WSL.
            reads::wsl_info(cancel)
        }
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn everything_exe() -> Option<PathBuf> {
    let mut cands = vec![
        PathBuf::from(r"C:\Program Files\Everything\Everything.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Everything\Everything.exe"),
    ];
    if let Some(local) = dirs::data_local_dir() {
        cands.push(local.join(r"Programs\Everything\Everything.exe"));
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn long_paths_enabled() -> Result<bool, String> {
    lucis_rover_platform::fs::long_paths_enabled()
        .map_err(|error| format!("Couldn't read Windows' long-path setting: {error}"))
}

#[cfg(test)]
mod tests {
    use super::updates::{parse_rclone_check, parse_winget_upgrades};
    use super::*;
    use crate::services::tasks::Wake;
    use std::{
        sync::{Mutex, atomic::AtomicBool, mpsc},
        thread,
        time::Duration,
    };

    pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

    pub(super) fn held_wake(late_failure: bool) -> (Wake, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let owner = thread::current().id();
        let held = AtomicBool::new(false);
        let (ready, waiting) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let wake = Wake::new(move |_| {
            if thread::current().id() != owner && !held.swap(true, Ordering::AcqRel) {
                ready.send(()).unwrap();
                released.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                assert!(!late_failure, "late component worker wake failure");
            }
        });
        (wake, waiting, release)
    }

    #[test]
    fn winget_upgrade_rows() {
        let out = "Name        Id              Version  Available Source\n\
                   ------------------------------------------------------\n\
                   Git         Git.Git         2.44.0   2.47.1    winget\n\
                   Everything 1.4 voidtools.Everything 1.4.1.1024 1.4.1.1026 winget\n\
                   Other       Foo.Bar         1.0      2.0       winget\n";
        let found = parse_winget_upgrades(out);
        assert_eq!(found.get(&Comp::Git).map(String::as_str), Some("2.47.1"));
        assert_eq!(
            found.get(&Comp::Everything).map(String::as_str),
            Some("1.4.1.1026")
        );
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn rclone_selfupdate_check() {
        let newer = "yours:  1.66.0\nlatest: 1.68.1  (released 2024-09-24)\n";
        assert_eq!(
            parse_rclone_check(newer).unwrap().as_deref(),
            Some("1.68.1")
        );
        let same = "yours:  1.68.1\nlatest: 1.68.1  (released 2024-09-24)\n";
        assert_eq!(parse_rclone_check(same).unwrap(), None);
    }

    #[test]
    fn failed_sources_keep_known_offers_without_marking_them_current() {
        let mut state = State {
            available: HashMap::from([(Comp::Git, "2.47.1".to_owned())]),
            checked: HashSet::from([Comp::Git]),
            checked_updates: true,
            ..Default::default()
        };
        let report = updates::UpdateCheck {
            checked: HashSet::from([Comp::Rclone]),
            errors: vec!["WinGet is unavailable".to_owned()],
            ..Default::default()
        };
        assert!(state.apply_check(report).is_err());
        assert_eq!(
            state.available.get(&Comp::Git).map(String::as_str),
            Some("2.47.1")
        );
        assert!(!state.checked.contains(&Comp::Git));
        assert!(!state.checked_updates);
        let report = updates::UpdateCheck {
            checked: HashSet::from([Comp::Git]),
            ..Default::default()
        };
        assert!(state.apply_check(report).is_ok());
        assert!(!state.available.contains_key(&Comp::Git));
    }

    #[test]
    fn detection_target_changes_invalidate_only_related_offers() {
        let before = Info {
            path: Some(PathBuf::from(r"C:\system\rclone.exe")),
            ..Default::default()
        };
        let after = Info {
            path: Some(PathBuf::from(r"C:\bundled\rclone.exe")),
            bundled: true,
            ..Default::default()
        };
        let mut state = State {
            info: HashMap::from([(Comp::Rclone, before)]),
            available: HashMap::from([
                (Comp::Rclone, "1.69.0".to_owned()),
                (Comp::Git, "2.47.1".to_owned()),
            ]),
            checked: HashSet::from([Comp::Rclone, Comp::Git]),
            checked_updates: true,
            ..Default::default()
        };
        state.apply_detection(HashMap::from([(Comp::Rclone, after)]));
        assert!(!state.available.contains_key(&Comp::Rclone));
        assert!(state.available.contains_key(&Comp::Git));
        assert!(!state.checked.contains(&Comp::Rclone));
        assert!(state.checked.contains(&Comp::Git));
        assert!(!state.checked_updates);
    }

    #[test]
    fn detected_version_changes_and_failed_reads_do_not_leave_old_offers_verified() {
        let info = Info {
            path: Some(PathBuf::from("git.exe")),
            version: Some("1.0".into()),
            ..Default::default()
        };
        let mut state = State {
            info: HashMap::from([(Comp::Git, info.clone())]),
            available: HashMap::from([(Comp::Git, "2.0".into())]),
            checked: HashSet::from([Comp::Git]),
            checked_updates: true,
            ..Default::default()
        };
        state.apply_detection(HashMap::from([(
            Comp::Git,
            Info {
                version: None,
                error: Some("version query failed".into()),
                ..info.clone()
            },
        )]));
        assert_eq!(state.available.get(&Comp::Git).unwrap(), "2.0");
        assert!(!state.checked.contains(&Comp::Git) && !state.checked_updates);
        state.info.insert(Comp::Git, info.clone());
        state.apply_detection(HashMap::from([(
            Comp::Git,
            Info {
                version: Some("2.0.0.0".into()),
                ..info
            },
        )]));
        assert!(!state.available.contains_key(&Comp::Git));
    }
}
