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

use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const LAUNCHER: &str = "LucisRover.exe";
pub const APP_EXE: &str = "LucisRover.exe";
const STATE: &str = "versions.json";
const HEALTHY: &str = ".started-ok";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub current: Option<String>,
    /// Versions that crashed on their first start; never chosen automatically.
    pub bad: Vec<String>,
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

    pub fn load(&self) -> State {
        fs::read(self.root.join(STATE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, state: &State) -> io::Result<()> {
        let tmp = self.root.join(format!("{STATE}.tmp"));
        fs::write(&tmp, serde_json::to_vec_pretty(state)?)?;
        fs::rename(tmp, self.root.join(STATE))
    }

    /// Installed versions, newest first.
    pub fn installed(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.app_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join(APP_EXE).is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        v.sort_by(|a, b| cmp_versions(b, a));
        v
    }

    /// The version to start: the chosen one if it's there and hasn't failed, else the newest
    /// that hasn't failed.
    pub fn choose(&self, state: &State) -> Option<String> {
        let ok = |v: &String| !state.bad.contains(v) && self.version_exe(v).is_file();
        state
            .current
            .clone()
            .filter(ok)
            .or_else(|| self.installed().into_iter().find(ok))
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
    pub fn prune(&self, current: &str, keep: usize) -> Vec<String> {
        let mut removed = Vec::new();
        let others: Vec<String> = self
            .installed()
            .into_iter()
            .filter(|v| v != current)
            .collect();
        for v in others.into_iter().skip(keep) {
            if fs::remove_dir_all(self.version_dir(&v)).is_ok() {
                removed.push(v);
            }
        }
        removed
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

    fn fake(root: &Path, versions: &[&str]) -> Layout {
        let l = Layout::new(root);
        for v in versions {
            fs::create_dir_all(l.version_dir(v)).unwrap();
            fs::write(l.version_exe(v), b"").unwrap();
        }
        l
    }

    #[test]
    fn choose_skips_bad_and_missing() {
        let dir = std::env::temp_dir().join(format!("mp-launch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let l = fake(&dir, &["0.1.0", "0.2.0", "0.10.0"]);
        assert_eq!(l.installed(), ["0.10.0", "0.2.0", "0.1.0"]);
        let mut s = State::default();
        assert_eq!(l.choose(&s).as_deref(), Some("0.10.0"));
        s.current = Some("0.2.0".into());
        assert_eq!(l.choose(&s).as_deref(), Some("0.2.0"));
        s.bad.push("0.2.0".into());
        assert_eq!(l.choose(&s).as_deref(), Some("0.10.0"));
        s.current = Some("9.9.9".into());
        assert_eq!(l.choose(&s).as_deref(), Some("0.10.0"));

        assert_eq!(l.prune("0.10.0", 1), ["0.1.0"]);
        assert_eq!(l.installed(), ["0.10.0", "0.2.0"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
