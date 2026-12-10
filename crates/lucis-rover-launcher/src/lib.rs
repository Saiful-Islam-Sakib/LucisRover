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

mod state;
pub use state::State;
#[cfg(windows)]
pub use state::VersionStore;

pub const LAUNCHER: &str = "LucisRover.exe";
pub const APP_EXE: &str = "LucisRover.exe";
#[cfg(windows)]
const STATE: &str = "versions.json";
const HEALTHY: &str = ".started-ok";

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
        let mut state = self.load()?;
        state.select(version)?;
        if !executable_exists(&self.version_exe(version))? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The requested app version is not installed; its selection was not saved.",
            ));
        }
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
    pub fn mark_healthy(&self, v: &str) -> io::Result<()> {
        fs::write(self.version_dir(v).join(HEALTHY), b"")
    }

    pub fn is_healthy(&self, v: &str) -> bool {
        self.version_dir(v).join(HEALTHY).is_file()
    }

    /// Deletes the oldest versions so at most `keep` remain besides the current one. Folders
    /// still in use (a window of that version is open) are skipped and retried next time.
    pub fn prune(&self, current: &str, keep: usize) -> io::Result<Vec<String>> {
        let mut removed = Vec::new();
        let others: Vec<String> = self
            .installed()?
            .into_iter()
            .filter(|v| v != current)
            .collect();
        for v in others.into_iter().skip(keep) {
            if fs::remove_dir_all(os_path(&self.version_dir(&v))).is_ok() {
                removed.push(v);
            }
        }
        Ok(removed)
    }
}

fn executable_exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(os_path(path)) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 40
        && version.chars().next().is_some_and(|c| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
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
/// before the release ("1.0.0-beta" < "1.0.0").
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let split = |s: &str| {
        let s = s.trim_start_matches('v');
        let (main, pre) = s.split_once('-').unwrap_or((s, ""));
        let nums: Vec<u64> = main.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        (nums, pre.to_owned())
    };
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
        (false, false) => ap.cmp(&bp),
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

        assert_eq!(l.prune("0.10.0", 1).unwrap(), ["0.1.0"]);
        assert_eq!(l.installed().unwrap(), ["0.10.0", "0.2.0"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
