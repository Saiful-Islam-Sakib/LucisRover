//! Saves and restores tabs, panes, favorites and recent folders between runs.
//!
//! Stored as JSON in `%APPDATA%\LucisRover\session.json`, or next to the executable when a
//! `portable.txt` file sits beside it (portable mode).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platform::dirs::AppDirs;

pub const MAX_RECENT: usize = 30;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SideState {
    #[serde(with = "lucis_rover_core::path_serde::vec")]
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// Per tab: the query of the saved search it shows (empty for plain folders).
    pub searches: Vec<String>,
    /// Archive tabs retain native fallback folders for older readers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<Option<lucis_rover_core::provider::ArchiveLocation>>,
}

/// A file-manager window besides the main one: its tabs and where it was.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub sides: Vec<SideState>,
    pub split: bool,
    pub split_ratio: f32,
    pub active_side: usize,
    /// Left, top (outer, screen points), width, height (inner).
    pub place: Option<[f32; 4]>,
    pub maximized: bool,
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
    #[serde(with = "lucis_rover_core::path_serde::vec")]
    pub favorites: Vec<PathBuf>,
    #[serde(with = "lucis_rover_core::path_serde::vec")]
    pub recent: Vec<PathBuf>,
    /// Folder visit counts for the Frequent section.
    pub visits: Vec<Visit>,
    /// Kept only so older settings can be migrated; `settings.json` owns this now.
    pub show_hidden: bool,
    /// Per-folder sort, grouping and view, most recently used first.
    #[serde(with = "lucis_rover_core::path_serde::pairs")]
    pub folder_views: Vec<(PathBuf, crate::settings::FolderView)>,
    /// Saved network locations (shares, WebDAV and FTP addresses).
    pub network_places: Vec<NetPlace>,
    /// Files and folders collected in the sidebar basket.
    #[serde(with = "lucis_rover_core::path_serde::vec")]
    pub basket: Vec<PathBuf>,
    /// Where each tool window (Storage, Properties…) was last left.
    pub tool_windows: std::collections::BTreeMap<String, [f32; 4]>,
    /// Where the main window was: left, top (outer, screen points), width, height (inner).
    pub place: Option<[f32; 4]>,
    pub maximized: bool,
    /// The other file-manager windows, reopened with the tabs.
    pub windows: Vec<WindowState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetPlace {
    pub name: String,
    /// A native share path or an entered WebDAV/FTP address.
    #[serde(with = "lucis_rover_core::path_serde")]
    pub address: PathBuf,
}

impl Session {
    pub const VERSION: u32 = 1;

    /// The settings folder: `LUCIS_ROVER_CONFIG_DIR` if set (tests), beside the exe in portable
    /// mode, otherwise `%APPDATA%\LucisRover`.
    pub fn dir() -> Option<PathBuf> {
        AppDirs::discover().config
    }

    pub(crate) fn normalized(mut self) -> Result<Self, String> {
        super::config::check_version(self.version, Self::VERSION)?;
        self.version = Self::VERSION;
        let windows = self.windows.iter_mut().flat_map(|w| w.sides.iter_mut());
        for side in self.sides.iter_mut().chain(windows) {
            if side.archives.len() > side.tabs.len() {
                return Err("Archive tab locations have no matching session tabs.".into());
            }
            side.active = side.active.min(side.tabs.len().saturating_sub(1));
        }
        Ok(self)
    }

    #[cfg(test)]
    pub fn to_json(&self) -> std::io::Result<String> {
        let mut s = self.clone();
        s.version = Self::VERSION;
        for side in &mut s.sides {
            side.active = side.active.min(side.tabs.len().saturating_sub(1));
        }
        serde_json::to_string_pretty(&s).map_err(std::io::Error::other)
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
    #[serde(with = "lucis_rover_core::path_serde")]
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
    fn extra_windows_round_trip_and_are_checked_like_the_main_one() {
        let s = Session {
            place: Some([10.0, 20.0, 900.0, 600.0]),
            maximized: true,
            windows: vec![WindowState {
                sides: vec![SideState {
                    tabs: vec![r"C:\a".into()],
                    active: 5,
                    ..Default::default()
                }],
                split: true,
                place: Some([40.0, 50.0, 800.0, 500.0]),
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        let back = back.normalized().unwrap();
        assert_eq!(back.place, s.place);
        assert!(back.maximized);
        assert_eq!(back.windows[0].place, s.windows[0].place);
        assert_eq!(back.windows[0].sides[0].active, 0, "active tab clamped");
        // Sessions written before windows were saved still load.
        let old: Session = serde_json::from_str(r#"{"version":1,"sides":[]}"#).unwrap();
        assert!(old.windows.is_empty() && old.place.is_none());
    }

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
        let back: Session = serde_json::from_str(&s.to_json().unwrap()).unwrap();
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
    fn tool_window_places_round_trip_and_older_files_load() {
        let mut s = Session::default();
        s.tool_windows
            .insert("storage".into(), [-1200.0, 40.0, 720.0, 520.0]);
        let back: Session = serde_json::from_str(&s.to_json().unwrap()).unwrap();
        assert_eq!(back.tool_windows, s.tool_windows);
        let old: Session = serde_json::from_str(r#"{"version":1,"split":true}"#).unwrap();
        assert!(old.split && old.tool_windows.is_empty());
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
