//! Saves and restores tabs, panes, favorites and recent folders between runs.
//!
//! Stored as JSON in `%APPDATA%\myProject\session.json`, or next to the executable when a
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
    /// Kept only so older settings can be migrated; `settings.json` owns this now.
    pub show_hidden: bool,
    /// Per-folder sort, grouping and view, most recently used first.
    pub folder_views: Vec<(PathBuf, crate::settings::FolderView)>,
}

impl Session {
    pub const VERSION: u32 = 1;

    /// The settings folder: `MYPROJECT_CONFIG_DIR` if set (tests), beside the exe in portable
    /// mode, otherwise `%APPDATA%\myProject`.
    pub fn dir() -> Option<PathBuf> {
        if let Some(d) = std::env::var_os("MYPROJECT_CONFIG_DIR") {
            return Some(d.into());
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(d) = exe_dir.filter(|d| d.join("portable.txt").is_file()) {
            return Some(d);
        }
        dirs::config_dir().map(|d| d.join("myProject"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_recent() {
        let s = Session {
            sides: vec![SideState {
                tabs: vec![r"C:\a".into(), r"D:\b c".into()],
                active: 1,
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
}
