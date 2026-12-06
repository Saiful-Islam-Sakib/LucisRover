//! Saves and restores tabs, panes, favorites and recent folders between runs.
//!
//! Stored as JSON in `%APPDATA%\LucisRover\session.json`, or next to the executable when a
//! `portable.txt` file sits beside it (portable mode).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const MAX_RECENT: usize = 30;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SideState {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// Per tab: the query of the saved search it shows (empty for plain folders).
    pub searches: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    pub sides: Vec<SideState>,
    pub split: bool,
    /// Left pane's share of the width in dual-pane mode (0 = default half).
    pub split_ratio: f32,
    pub active_side: usize,
    pub favorites: Vec<PathBuf>,
    pub recent: Vec<PathBuf>,
    /// Folder visit counts for the Frequent section.
    pub visits: Vec<Visit>,
    /// Kept only so older settings can be migrated; `settings.json` owns this now.
    pub show_hidden: bool,
    /// Per-folder sort, grouping and view, most recently used first.
    pub folder_views: Vec<(PathBuf, crate::settings::FolderView)>,
    /// Saved network locations (shares, WebDAV and FTP addresses).
    pub network_places: Vec<NetPlace>,
    /// Files and folders collected in the sidebar basket.
    pub basket: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetPlace {
    pub name: String,
    /// What the user typed: `\\server\share`, `https://…` (WebDAV) or `ftp://…`.
    pub address: String,
}

impl Session {
    pub const VERSION: u32 = 1;

    /// The settings folder: `LUCIS_ROVER_CONFIG_DIR` if set (tests), beside the exe in portable
    /// mode, otherwise `%APPDATA%\LucisRover`.
    pub fn dir() -> Option<PathBuf> {
        if let Some(d) = std::env::var_os("LUCIS_ROVER_CONFIG_DIR") {
            return Some(d.into());
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(d) = exe_dir.filter(|d| d.join("portable.txt").is_file()) {
            return Some(d);
        }
        dirs::config_dir().map(|d| d.join("LucisRover"))
    }

    /// The app was called "myProject" before; on the first start after the rename, its settings
    /// (`%APPDATA%`) and indexes (`%LOCALAPPDATA%`) move to the new folders.
    pub fn migrate_legacy() {
        if std::env::var_os("LUCIS_ROVER_CONFIG_DIR").is_some() {
            return;
        }
        for base in [dirs::config_dir(), dirs::data_local_dir()]
            .into_iter()
            .flatten()
        {
            let (old, new) = (base.join("myProject"), base.join("LucisRover"));
            if old.is_dir() && !new.exists() {
                let _ = fs::rename(&old, &new);
            }
        }
    }

    /// Reads a file from the settings folder.
    pub fn read_config(name: &str) -> Option<String> {
        Self::dir().and_then(|d| fs::read_to_string(d.join(name)).ok())
    }

    /// Writes a file in the settings folder atomically (temp file + rename), so a crash never
    /// leaves it half-written.
    pub fn write_config(name: &str, contents: &str) -> std::io::Result<()> {
        let Some(dir) = Self::dir() else {
            return Ok(());
        };
        fs::create_dir_all(&dir)?;
        let file = dir.join(name);
        let tmp = dir.join(format!("{name}.tmp"));
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, &file)
    }

    /// Loads the saved session; a missing or unreadable file gives the default session.
    pub fn load() -> Self {
        Self::read_config("session.json")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Serializes the session. Paths that aren't valid Unicode are skipped, since JSON can't hold them.
    pub fn to_json(&self) -> String {
        let mut s = self.clone();
        s.version = Self::VERSION;
        let ok = |p: &PathBuf| p.to_str().is_some();
        for side in &mut s.sides {
            side.tabs.retain(ok);
            side.active = side.active.min(side.tabs.len().saturating_sub(1));
        }
        s.favorites.retain(ok);
        s.recent.retain(ok);
        s.visits.retain(|v| ok(&v.path));
        s.folder_views.retain(|(p, _)| ok(p));
        serde_json::to_string_pretty(&s).unwrap_or_default()
    }

    /// Saves the session JSON.
    pub fn save_json(json: &str) -> std::io::Result<()> {
        Self::write_config("session.json", json)
    }
}

pub const MAX_FOLDER_VIEWS: usize = 500;

/// Remembers `view` for `path` (most recent first, capped at [`MAX_FOLDER_VIEWS`]).
pub fn remember_view(
    views: &mut Vec<(PathBuf, crate::settings::FolderView)>,
    path: &Path,
    view: crate::settings::FolderView,
) {
    views.retain(|(p, _)| p != path);
    views.insert(0, (path.to_path_buf(), view));
    views.truncate(MAX_FOLDER_VIEWS);
}

/// Moves `path` to the front of `recent`, removing duplicates and trimming to [`MAX_RECENT`].
pub fn push_recent(recent: &mut Vec<PathBuf>, path: &Path) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_path_buf());
    recent.truncate(MAX_RECENT);
}

pub const MAX_VISITS: usize = 200;
/// Folders need this many visits before they count as frequent.
pub const MIN_FREQUENT_VISITS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub path: PathBuf,
    pub count: u32,
    /// Unix seconds of the last visit.
    pub last: u64,
}

/// Visit count weighted by how long ago the folder was last opened ("frecency").
fn score(v: &Visit, now: u64) -> f64 {
    let days = now.saturating_sub(v.last) / 86_400;
    let weight = match days {
        0..=3 => 1.0,
        4..=13 => 0.7,
        14..=30 => 0.5,
        31..=90 => 0.3,
        _ => 0.1,
    };
    f64::from(v.count) * weight
}

/// Counts a visit to `path`; when the list is full the lowest-scoring folder is dropped.
pub fn record_visit(visits: &mut Vec<Visit>, path: &Path, now: u64) {
    if let Some(v) = visits.iter_mut().find(|v| v.path == path) {
        v.count = v.count.saturating_add(1);
        v.last = now;
        return;
    }
    if visits.len() >= MAX_VISITS
        && let Some(i) = (0..visits.len())
            .min_by(|&a, &b| score(&visits[a], now).total_cmp(&score(&visits[b], now)))
    {
        visits.swap_remove(i);
    }
    visits.push(Visit {
        path: path.to_path_buf(),
        count: 1,
        last: now,
    });
}

/// The most frequently used folders, best first.
pub fn frequent(visits: &[Visit], now: u64) -> Vec<&Path> {
    let mut v: Vec<&Visit> = visits
        .iter()
        .filter(|v| v.count >= MIN_FREQUENT_VISITS)
        .collect();
    v.sort_by(|a, b| score(b, now).total_cmp(&score(a, now)));
    v.into_iter().map(|v| v.path.as_path()).collect()
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_recent() {
        let s = Session {
            sides: vec![SideState {
                tabs: vec![r"C:\a".into(), r"D:\b c".into()],
                active: 1,
                ..Default::default()
            }],
            split: true,
            favorites: vec![r"C:\fav".into()],
            ..Default::default()
        };
        let back: Session = serde_json::from_str(&s.to_json()).unwrap();
        assert_eq!(back.sides, s.sides);
        assert_eq!(back.version, Session::VERSION);
        assert!(back.split);

        // Unknown and missing fields are tolerated.
        let old: Session = serde_json::from_str(r#"{"split":true,"future":1}"#).unwrap();
        assert!(old.split && old.sides.is_empty());

        let mut r = vec![];
        for p in ["a", "b", "a"] {
            push_recent(&mut r, Path::new(p));
        }
        assert_eq!(r, [PathBuf::from("a"), PathBuf::from("b")]);
    }

    #[test]
    fn frequent_prefers_recent_heavy_use() {
        let day = 86_400;
        let now = 1000 * day;
        let mut v = vec![];
        for _ in 0..3 {
            record_visit(&mut v, Path::new("once-busy"), now - 200 * day);
        }
        for _ in 0..3 {
            record_visit(&mut v, Path::new("today"), now);
        }
        record_visit(&mut v, Path::new("rare"), now);
        assert_eq!(
            frequent(&v, now),
            [Path::new("today"), Path::new("once-busy")]
        );

        // A full list evicts the lowest score, not the newcomer.
        let mut full: Vec<Visit> = (0..MAX_VISITS)
            .map(|i| Visit {
                path: i.to_string().into(),
                count: 5,
                last: now,
            })
            .collect();
        full[7].last = 0;
        record_visit(&mut full, Path::new("new"), now);
        assert_eq!(full.len(), MAX_VISITS);
        assert!(full.iter().all(|v| v.path != Path::new("7")));
        assert!(full.iter().any(|v| v.path == Path::new("new")));
    }
}
