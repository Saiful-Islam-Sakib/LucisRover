//! Feature state and non-rendering logic.

use crate::settings::ViewMode;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Alt+Shift+1..9 opens the first nine workspaces.
pub const SHORTCUTS: usize = 9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsTab {
    #[serde(with = "lucis_rover_core::path_serde")]
    pub path: PathBuf,
    #[serde(default)]
    pub view: Option<ViewMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<lucis_rover_core::provider::ArchiveLocation>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WsSide {
    pub tabs: Vec<WsTab>,
    pub active: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub sides: Vec<WsSide>,
    pub split: bool,
    pub split_ratio: f32,
    pub active_side: usize,
}

impl Layout {
    pub(super) fn tab_count(&self) -> usize {
        self.sides
            .iter()
            .take(if self.split { 2 } else { 1 })
            .map(|s| s.tabs.len())
            .sum()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub layout: Layout,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub version: u32,
    pub list: Vec<Workspace>,
    /// The open workspace; `None` when the tabs don't belong to one.
    pub current: Option<String>,
    /// The tabs that were open before switching into a workspace.
    pub previous: Option<Layout>,
}

pub(super) fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Workspaces {
    pub const VERSION: u32 = 1;
    /// Windows saving at once keep each other's workspaces: one per name.
    pub(crate) const ITEMS: crate::services::stores::json::ItemKeys = &[("list", &["name"])];

    pub(crate) fn normalized(mut self) -> Result<Self, String> {
        crate::services::stores::config::check_version(self.version, Self::VERSION)?;
        self.version = Self::VERSION;
        if self
            .current
            .as_deref()
            .is_some_and(|c| self.get(c).is_none())
        {
            self.current = None;
        }
        Ok(self)
    }

    #[cfg(test)]
    pub fn to_json(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(self).map_err(std::io::Error::other)
    }

    pub fn get(&self, name: &str) -> Option<&Workspace> {
        self.list.iter().find(|w| same(&w.name, name))
    }

    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut Workspace> {
        self.list.iter_mut().find(|w| same(&w.name, name))
    }

    /// Stores `layout` in the open workspace (no-op when none is open).
    pub fn update_current(&mut self, layout: Layout) {
        if let Some(c) = self.current.clone()
            && let Some(w) = self.get_mut(&c)
        {
            w.layout = layout;
        }
    }

    /// Adds a workspace; false if the name is taken.
    pub fn add(&mut self, name: &str, layout: Layout) -> bool {
        if self.get(name).is_some() {
            return false;
        }
        self.list.push(Workspace {
            name: name.to_owned(),
            layout,
        });
        true
    }

    pub fn rename(&mut self, old: &str, new: &str) -> bool {
        if !same(old, new) && self.get(new).is_some() {
            return false;
        }
        let Some(w) = self.get_mut(old) else {
            return false;
        };
        w.name = new.to_owned();
        if self.current.as_deref().is_some_and(|c| same(c, old)) {
            self.current = Some(new.to_owned());
        }
        true
    }

    pub fn delete(&mut self, name: &str) {
        self.list.retain(|w| !same(&w.name, name));
        if self.current.as_deref().is_some_and(|c| same(c, name)) {
            self.current = None;
        }
    }

    pub fn is_current(&self, name: &str) -> bool {
        self.current.as_deref().is_some_and(|c| same(c, name))
    }
}

/// The name dialog for saving or renaming a workspace.
pub(crate) struct WsDialog {
    /// `None` saves the current tabs as a new workspace.
    pub(super) rename: Option<String>,
    pub(super) name: String,
    pub(super) error: Option<String>,
    pub(super) focus: u8,
}

/// What the workspace menu or sidebar asked for.
pub(crate) enum WsAction {
    Open(String),
    SaveAs,
    Rename(String),
    Delete(String),
    Previous,
    Close,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(paths: &[&str]) -> Layout {
        Layout {
            sides: vec![WsSide {
                tabs: paths
                    .iter()
                    .map(|p| WsTab {
                        path: PathBuf::from(p),
                        view: None,
                        archive: None,
                    })
                    .collect(),
                active: 0,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn names_are_unique_and_rename_follows_current() {
        let mut w = Workspaces::default();
        assert!(w.add("Work", layout(&["C:\\a"])));
        assert!(!w.add("work", layout(&[])), "case-insensitive");
        w.current = Some("Work".into());
        assert!(w.add("Play", layout(&[])));
        assert!(!w.rename("Work", "PLAY"));
        assert!(w.rename("Work", "Office"));
        assert_eq!(w.current.as_deref(), Some("Office"));
        w.update_current(layout(&["C:\\b", "C:\\c"]));
        assert_eq!(w.get("office").unwrap().layout.tab_count(), 2);
        w.delete("Office");
        assert!(w.current.is_none());
        assert_eq!(w.list.len(), 1);
    }

    #[test]
    fn round_trips_json() {
        let mut w = Workspaces::default();
        w.add("Work", layout(&["C:\\a"]));
        w.previous = Some(layout(&["D:\\x"]));
        let back: Workspaces = serde_json::from_str(&w.to_json().unwrap()).unwrap();
        assert_eq!(back, w);
    }
}
