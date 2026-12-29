//! The installed layout, shared by the launcher and the app's updater:
//!
//! ```text
//! <root>\LucisRover.exe          the launcher (this crate's binary)
//! <root>\versions.json          which version to start, and versions that failed to start
//! <root>\app\<version>\         one folder per installed version, side by side
//! <root>\tools\                 bundled third-party programs (rclone)
//! ```
//!
//! Versions sit side by side, so an update never replaces files that are in use, and going back
//! is just pointing `versions.json` at another folder.

#![forbid(unsafe_code)]

use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
};

use lucis_rover_platform::fs::os_path;
pub use lucis_rover_services::updates::valid_version;

mod state;
#[cfg(windows)]
pub mod uninstall_entry;
pub use state::State;
#[cfg(windows)]
pub use state::VersionStore;

pub const LAUNCHER: &str = "LucisRover.exe";
pub const APP_EXE: &str = "LucisRover.exe";
#[cfg(windows)]
const STATE: &str = "versions.json";

#[cfg(windows)]
fn executable_lease(exe: &Path) -> io::Result<Option<lucis_rover_services::updates::VersionUse>> {
    let Some(layout) = Layout::of_app_exe(exe) else {
        return Ok(None);
    };
    let version = exe
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| valid_version(name))
        .ok_or_else(|| {
            io::Error::other("The installed executable is outside a valid version folder.")
        })?;
    lucis_rover_services::updates::use_version(&layout.root, version).map(Some)
}

/// Used by both installed entrypoints before configuration, pipe connection or other work.
#[cfg(windows)]
pub fn retain_running_version() -> io::Result<()> {
    static USE: std::sync::OnceLock<
        Result<Option<lucis_rover_services::updates::VersionUse>, String>,
    > = std::sync::OnceLock::new();
    USE.get_or_init(|| {
        std::env::current_exe().and_then(|exe| executable_lease(&exe)).map_err(|error| {
            format!("The running version could not be protected from retirement: {error}. Startup was stopped before application or helper work began.")
        })
    }).as_ref().map(|_| ()).map_err(|error| io::Error::other(error.clone()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The layout an app exe runs from, if it was installed (`<root>\app\<version>\exe`).
    pub fn of_app_exe(exe: &Path) -> Option<Self> {
        let app = exe.parent()?.parent()?;
        if !app.file_name()?.eq_ignore_ascii_case("app") {
            return None;
        }
        let root = app.parent()?;
        root.join(LAUNCHER).is_file().then(|| Self::new(root))
    }

    pub fn launcher(&self) -> PathBuf {
        self.root.join(LAUNCHER)
    }

    pub fn app_dir(&self) -> PathBuf {
        self.root.join("app")
    }

    pub fn version_dir(&self, v: &str) -> PathBuf {
        self.app_dir().join(v)
    }

    pub fn version_exe(&self, v: &str) -> PathBuf {
        self.version_dir(v).join(APP_EXE)
    }

    #[cfg(windows)]
    pub fn load(&self) -> io::Result<VersionStore> {
        VersionStore::open(&self.root.join(STATE))
    }

    #[cfg(windows)]
    pub fn select_installed_version(&self, version: &str) -> io::Result<()> {
        let _writes = lucis_rover_services::persistence::lock_directory_writes(&self.root)?;
        let mut state = self.load()?;
        state.select(version)?;
        if !executable_exists(&self.version_exe(version))? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The requested app version is not installed; its selection was not saved.",
            ));
        }
        let _usage = lucis_rover_services::updates::for_launch(&self.root, version)?;
        state.save()
    }

    /// Installed versions, newest first.
    pub fn installed(&self) -> io::Result<Vec<String>> {
        let mut versions = Vec::new();
        for entry in fs::read_dir(os_path(&self.app_dir()))? {
            let entry = entry?;
            let Ok(version) = entry.file_name().into_string() else {
                continue;
            };
            if valid_version(&version) && executable_exists(&self.version_exe(&version))? {
                versions.push(version);
            }
        }
        versions.sort_by(|a, b| cmp_versions(b, a));
        Ok(versions)
    }

    /// The version to start: the chosen one if it's there and hasn't failed, else the newest
    /// that hasn't failed.
    pub fn choose(&self, state: &State) -> io::Result<Option<String>> {
        state.validate()?;
        if let Some(version) = &state.current
            && !state.bad.contains(version)
            && executable_exists(&self.version_exe(version))?
        {
            return Ok(Some(version.clone()));
        }
        Ok(self
            .installed()?
            .into_iter()
            .find(|version| !state.bad.contains(version)))
    }

    /// Written by the app once its first window has drawn.
    #[cfg(windows)]
    pub fn mark_healthy(&self, v: &str) -> io::Result<()> {
        lucis_rover_services::updates::acknowledge_startup(&self.root, v)
    }

    #[cfg(windows)]
    pub fn is_healthy(&self, v: &str) -> io::Result<bool> {
        lucis_rover_services::updates::startup_acknowledged(&self.root, v)
    }

    /// Retires receipted old versions while preserving running, selected, legacy and edited data.
    #[cfg(windows)]
    pub fn prune(
        &self,
        current: &str,
        keep: usize,
    ) -> io::Result<lucis_rover_services::updates::Cleanup> {
        let _writes = lucis_rover_services::persistence::lock_directory_writes(&self.root)?;
        let state = self.load()?;
        let selected = self.choose(state.state())?;
        let mut others: Vec<String> = self
            .installed()?
            .into_iter()
            .filter(|v| v != current && selected.as_ref() != Some(v))
            .skip(keep)
            .collect();
        for version in lucis_rover_services::updates::retiring_versions(&self.root)? {
            if version != current
                && selected.as_ref() != Some(&version)
                && !others.contains(&version)
            {
                others.push(version);
            }
        }
        lucis_rover_services::updates::cleanup(&self.root, &others)
    }
}

fn executable_exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(os_path(path)) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The text a release key signs for an update package: the version and the package's SHA-256
/// (hex), so neither can be swapped for another release's.
pub fn update_message(version: &str, sha256: &str) -> String {
    format!(
        "Lucis Rover update\n{version}\n{}",
        sha256.to_ascii_lowercase()
    )
}

/// The text the root key signs to certify release key number `serial` (its public key, hex).
pub fn release_key_message(serial: u32, key: &str) -> String {
    format!(
        "Lucis Rover release key\n{serial}\n{}",
        key.trim().to_ascii_lowercase()
    )
}

/// Compares dotted versions numerically ("0.10.0" > "0.9.2"); a pre-release suffix sorts
/// before the release ("1.0.0-beta" < "1.0.0"), and pre-release identifiers follow SemVer
/// ("rc.2" < "rc.10"). Build metadata ("+...") is ignored.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    fn split(s: &str) -> (Vec<u64>, &str) {
        let s = s.trim_start_matches('v');
        let s = s.split_once('+').map_or(s, |(version, _)| version);
        let (main, pre) = s.split_once('-').unwrap_or((s, ""));
        let nums = main.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (nums, pre)
    }
    let ((an, ap), (bn, bp)) = (split(a), split(b));
    let len = an.len().max(bn.len());
    for i in 0..len {
        let (x, y) = (
            an.get(i).copied().unwrap_or(0),
            bn.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x.cmp(&y);
        }
    }
    match (ap.is_empty(), bp.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => cmp_prerelease(ap, bp),
    }
}

fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.split('.'), b.split('.'));
    loop {
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            },
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        assert_eq!(cmp_versions("0.10.0", "0.9.2"), Ordering::Greater);
        assert_eq!(cmp_versions("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(cmp_versions("1.0.0-beta", "1.0.0"), Ordering::Less);
        assert_eq!(cmp_versions("v2.0.0", "1.9.9"), Ordering::Greater);
    }

    #[test]
    fn prerelease_identifiers_follow_semver() {
        assert_eq!(cmp_versions("0.1.2-rc.2", "0.1.2-rc.10"), Ordering::Less);
        assert_eq!(cmp_versions("0.1.2-rc.10", "0.1.2"), Ordering::Less);
        assert_eq!(cmp_versions("0.1.2-rc.1", "0.1.1"), Ordering::Greater);
        assert_eq!(cmp_versions("1.0.0-alpha", "1.0.0-alpha.1"), Ordering::Less);
        assert_eq!(cmp_versions("1.0.0-1", "1.0.0-alpha"), Ordering::Less);
        assert_eq!(
            cmp_versions("1.0.0-rc.1+build.5", "1.0.0-rc.1"),
            Ordering::Equal
        );
    }

    #[cfg(windows)]
    fn fake(root: &Path, versions: &[&str]) -> Layout {
        let l = Layout::new(root);
        for v in versions {
            fs::create_dir_all(l.version_dir(v)).unwrap();
            fs::write(l.version_exe(v), b"").unwrap();
        }
        l
    }

    #[test]
    #[cfg(windows)]
    fn choose_skips_bad_and_missing() {
        let suffix = lucis_rover_platform::random::bytes::<16>().unwrap();
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("lucis-launch-{suffix}"));
        fs::create_dir(&dir).unwrap();
        let l = fake(&dir, &["0.1.0", "0.2.0", "0.10.0"]);
        assert_eq!(l.installed().unwrap(), ["0.10.0", "0.2.0", "0.1.0"]);
        let mut s = State::default();
        assert_eq!(l.choose(&s).unwrap().as_deref(), Some("0.10.0"));
        s.current = Some("0.2.0".into());
        assert_eq!(l.choose(&s).unwrap().as_deref(), Some("0.2.0"));
        s.bad.push("0.2.0".into());
        assert_eq!(l.choose(&s).unwrap().as_deref(), Some("0.10.0"));
        s.current = Some("9.9.9".into());
        assert_eq!(l.choose(&s).unwrap().as_deref(), Some("0.10.0"));

        let cleaned = l.prune("0.10.0", 1).unwrap();
        assert!(cleaned.removed.is_empty());
        assert!(
            cleaned
                .notes
                .iter()
                .any(|note| note.contains("no producer receipt"))
        );
        assert_eq!(l.installed().unwrap(), ["0.10.0", "0.2.0", "0.1.0"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn app_and_helper_entrypoints_protect_the_actual_folder_not_the_build_version() {
        use lucis_rover_services::updates::{LIFECYCLE_DOCUMENT, LIFECYCLE_FILE};
        let suffix = lucis_rover_platform::random::bytes::<16>().unwrap();
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("lucis-launch-entry-{suffix}"));
        fs::create_dir(&dir).unwrap();
        let layout = fake(&dir, &["2.3.4"]);
        fs::write(layout.launcher(), b"owned launcher").unwrap();
        let resource = layout.version_dir("2.3.4").join(LIFECYCLE_FILE);
        fs::write(&resource, LIFECYCLE_DOCUMENT).unwrap();
        let helper = layout.version_dir("2.3.4").join("lucis-rover-helper.exe");
        fs::write(&helper, b"owned helper").unwrap();
        let app = executable_lease(&layout.version_exe("2.3.4"))
            .unwrap()
            .unwrap();
        let service = executable_lease(&helper).unwrap().unwrap();
        assert!(lucis_rover_platform::fs::open_for_update(&resource).is_err());
        drop(app);
        assert!(lucis_rover_platform::fs::open_for_update(&resource).is_err());
        drop(service);
        drop(lucis_rover_platform::fs::open_for_update(&resource).unwrap());
        fs::remove_file(&resource).unwrap();
        assert!(executable_lease(&helper).is_err());
        assert!(
            executable_lease(&dir.join("portable.exe"))
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(&dir).unwrap();
        assert!(!dir.exists());
    }
}
