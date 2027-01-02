//! Pane/tab, navigation history, layout and drag ownership independent of App services.

use crate::{
    session,
    settings::{FolderView, ViewMode},
    watch::FolderWatch,
};
use eframe::egui::Rect;
use lucis_rover_core::{pane::Pane, path::display_path, tabs::TabSet};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

const MAX_CLOSED: usize = 25;

/// One tab: a folder view plus its change watcher.
pub(crate) struct Tab {
    /// Stable id so each tab keeps its own scroll position.
    pub id: u64,
    pub pane: Pane,
    pub watch: FolderWatch,
    /// Restored tabs load lazily the first time they're shown.
    pub(in crate::app) pending: Option<PathBuf>,
    pub(in crate::app) seen: Option<PathBuf>,
    pub view: ViewMode,
    /// The folder whose remembered view settings were last applied.
    pub(crate) view_for: Option<PathBuf>,
    /// The toolbar search box's query and state for this tab.
    pub search: crate::boxsearch::BoxSearch,
    /// Virtual entries never populate `pane`, which remains empty in an archive tab.
    pub(crate) archive: Option<crate::archive_ui::ArchiveState>,
}

impl Tab {
    pub(crate) fn provider_location(&self) -> Option<lucis_rover_core::provider::Location> {
        match &self.archive {
            Some(archive) => archive
                .location()
                .cloned()
                .map(lucis_rover_core::provider::Location::Archive),
            None => self
                .path()
                .map(|path| lucis_rover_core::provider::Location::Filesystem(path.to_path_buf())),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        if self.archive.is_some() {
            None
        } else {
            self.pane.current().or(self.pending.as_deref())
        }
    }

    pub(crate) fn persisted_path(&self) -> Option<PathBuf> {
        if let Some(archive) = &self.archive {
            archive
                .path()
                .and_then(Path::parent)
                .filter(|path| !path.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .or_else(|| Some(lucis_rover_core::path::this_pc()))
        } else {
            self.path().map(Path::to_path_buf)
        }
    }

    pub fn title(&self) -> String {
        if let Some(location) = self.archive.as_ref().and_then(|archive| archive.location()) {
            let file = location
                .container()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            return if location.member().is_empty() {
                file.into_owned()
            } else {
                format!("{file} / {}", location.member())
            };
        }
        if let Some(label) = &self.search.label {
            return label.clone();
        }
        self.folder_title()
    }

    /// The folder's name, ignoring any search label.
    pub fn folder_title(&self) -> String {
        match self.path() {
            Some(p) if lucis_rover_core::path::is_this_pc(p) => "This PC".into(),
            Some(p) if lucis_rover_core::path::is_network(p) => "Network".into(),
            Some(p) if lucis_rover_core::path::is_recycle_bin(p) => "Recycle Bin".into(),
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| display_path(p).trim_end_matches('\\').to_owned()),
            None => "New tab".into(),
        }
    }
}

/// One side of the window (left or right in dual-pane mode).
pub(crate) struct Side {
    pub tabs: TabSet<Tab>,
    /// `Some` while the address bar is in text-edit mode.
    pub address: Option<String>,
    pub focus_address: bool,
    pub focus_filter: bool,
    pub filter_had_focus: bool,
    pub rect: Rect,
    /// The inline rename (or new-folder name) field, if open.
    pub rename: Option<crate::jobs::Rename>,
    /// Columns in the current icon grid, for Up/Down navigation.
    pub grid_cols: usize,
    /// Where the keyboard cursor's row was last drawn (anchors keyboard-opened menus).
    pub cursor_rect: Option<Rect>,
    /// Last scroll offset and viewport height of the file list.
    pub scroll: (f32, f32),
}

impl Side {
    pub(crate) fn new(tab: Tab) -> Self {
        Self {
            tabs: TabSet::new(tab),
            address: None,
            focus_address: false,
            focus_filter: false,
            filter_had_focus: false,
            rect: Rect::NOTHING,
            rename: None,
            grid_cols: 1,
            cursor_rect: None,
            scroll: (0.0, 0.0),
        }
    }
}

/// What each file-manager window has of its own. The rest of [`Navigation`] (recent folders,
/// visits, folder views) is shared by every window.
pub(crate) struct WindowNav {
    sides: [Side; 2],
    split: bool,
    split_ratio: f32,
    active: usize,
    closed: Vec<lucis_rover_core::provider::Location>,
    drop_hover: Option<PathBuf>,
    external_drag: Option<Vec<PathBuf>>,
    tab_spring: Option<(u64, Instant)>,
    type_ahead: (String, Instant),
}

impl WindowNav {
    /// Dual-pane on, the left pane's share and the active side, for saving.
    pub(crate) fn layout(&self) -> (bool, f32, usize) {
        (self.split, self.split_ratio, self.active)
    }

    pub(crate) fn visible_sides_mut(&mut self) -> impl Iterator<Item = &mut Side> {
        let shown = if self.split { 2 } else { 1 };
        self.sides.iter_mut().take(shown)
    }

    /// A window showing one tab, the right side ready for dual-pane mode.
    pub(crate) fn new(left: Side, right: Side) -> Self {
        Self::restored(left, right, false, 0.5, 0)
    }

    /// A window with these sides and dual-pane layout, as a session saved it.
    pub(crate) fn restored(
        left: Side,
        right: Side,
        split: bool,
        split_ratio: f32,
        active: usize,
    ) -> Self {
        Self {
            sides: [left, right],
            split,
            split_ratio: if (0.1..=0.9).contains(&split_ratio) {
                split_ratio
            } else {
                0.5
            },
            active: if split { active.min(1) } else { 0 },
            closed: Vec::new(),
            drop_hover: None,
            external_drag: None,
            tab_spring: None,
            type_ahead: (String::new(), Instant::now()),
        }
    }
}

pub(crate) struct Navigation {
    pub(crate) sides: [Side; 2],
    pub(crate) split: bool,
    /// Left pane's share of the width in dual-pane mode.
    pub(crate) split_ratio: f32,
    pub(crate) active: usize,
    pub(crate) recent: Vec<PathBuf>,
    pub(crate) visits: Vec<session::Visit>,
    /// Items being dragged inside the window, and the drop target under the pointer this frame.
    pub(crate) drag: Option<crate::dragdrop::ItemDrag>,
    pub(crate) drop_hover: Option<PathBuf>,
    /// Files being dragged over the window from another app.
    pub(crate) external_drag: Option<Vec<PathBuf>>,
    /// A tab an item drag is resting on (tab id, since when), to open it after a moment.
    pub(crate) tab_spring: Option<(u64, Instant)>,
    pub(crate) folder_views: Vec<(PathBuf, FolderView)>,
    pub(in crate::app) closed: Vec<lucis_rover_core::provider::Location>,
    pub(in crate::app) type_ahead: (String, Instant),
}

impl Navigation {
    pub(crate) fn from_session(sides: [Side; 2], saved: &session::Session) -> Self {
        Self {
            sides,
            split: saved.split,
            split_ratio: if (0.1..=0.9).contains(&saved.split_ratio) {
                saved.split_ratio
            } else {
                0.5
            },
            active: if saved.split {
                saved.active_side.min(1)
            } else {
                0
            },
            recent: saved.recent.clone(),
            visits: saved.visits.clone(),
            drag: None,
            drop_hover: None,
            external_drag: None,
            tab_spring: None,
            folder_views: saved.folder_views.clone(),
            closed: Vec::new(),
            type_ahead: (String::new(), Instant::now()),
        }
    }

    /// Makes `window` the one the app draws and acts on, keeping the shared parts.
    pub(crate) fn swap_window(&mut self, window: &mut WindowNav) {
        use std::mem::swap;
        swap(&mut self.sides, &mut window.sides);
        swap(&mut self.split, &mut window.split);
        swap(&mut self.split_ratio, &mut window.split_ratio);
        swap(&mut self.active, &mut window.active);
        swap(&mut self.closed, &mut window.closed);
        swap(&mut self.drop_hover, &mut window.drop_hover);
        swap(&mut self.external_drag, &mut window.external_drag);
        swap(&mut self.tab_spring, &mut window.tab_spring);
        swap(&mut self.type_ahead, &mut window.type_ahead);
    }

    /// Every side of the window that isn't swapped in, for work that must see all windows.
    pub(crate) fn window_sides(window: &WindowNav) -> &[Side; 2] {
        &window.sides
    }

    pub(crate) fn pane(&self, side: usize) -> &Pane {
        &self.sides[side].tabs.active().pane
    }

    pub(crate) fn pane_mut(&mut self, side: usize) -> &mut Pane {
        &mut self.sides[side].tabs.active_mut().pane
    }

    pub(crate) fn current(&self, side: usize) -> Option<PathBuf> {
        self.location(side)
            .filter(|p| !lucis_rover_core::path::is_page(p))
    }

    pub(crate) fn location(&self, side: usize) -> Option<PathBuf> {
        self.sides[side].tabs.active().path().map(Path::to_path_buf)
    }

    pub(crate) fn visible_sides(&self) -> std::ops::Range<usize> {
        0..if self.split { 2 } else { 1 }
    }

    pub(crate) fn close_tab(&mut self, side: usize, index: usize) {
        if let Some(tab) = self.sides[side].tabs.close(index) {
            if let Some(location) = tab.provider_location() {
                self.closed.push(location);
                if self.closed.len() > MAX_CLOSED {
                    self.closed.remove(0);
                }
            }
        } else if self.split {
            // Closing the last tab of a side closes dual-pane mode, like closing a split editor.
            self.split = false;
            if side == 0 {
                self.sides.swap(0, 1);
            }
            self.active = 0;
        }
    }

    pub(crate) fn move_tab(&mut self, from: (usize, usize), to: (usize, usize)) {
        if from.0 == to.0 {
            self.sides[from.0].tabs.move_tab(from.1, to.1);
        } else if let Some(tab) = self.sides[from.0].tabs.close(from.1) {
            self.sides[to.0].tabs.insert(to.1, tab, true);
            self.active = to.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(paths: &[&str], first_id: u64) -> Side {
        let tabs = paths
            .iter()
            .enumerate()
            .map(|(offset, path)| Tab {
                id: first_id + offset as u64,
                pane: Pane::new(|| {}),
                watch: FolderWatch::new(),
                pending: Some(PathBuf::from(path)),
                seen: None,
                view: ViewMode::Details,
                view_for: None,
                search: Default::default(),
                archive: None,
            })
            .collect();
        Side {
            tabs: TabSet::from_vec(tabs, 0).unwrap(),
            address: None,
            focus_address: false,
            focus_filter: false,
            filter_had_focus: false,
            rect: Rect::NOTHING,
            rename: None,
            grid_cols: 1,
            cursor_rect: None,
            scroll: (0.0, 0.0),
        }
    }

    #[test]
    fn archive_tabs_have_no_native_targets_and_keep_typed_identity_when_moved_and_closed() {
        use lucis_rover_core::provider::{ArchiveLocation, Location};
        let location = ArchiveLocation::root(r"C:\owned\sample.zip".into())
            .child("docs")
            .unwrap();
        let mut navigation = Navigation::from_session(
            [side(&["native", "archive"], 1), side(&["other"], 3)],
            &session::Session::default(),
        );
        let tab = navigation.sides[0].tabs.iter_mut().nth(1).unwrap();
        tab.pending = None;
        tab.archive = Some(crate::archive_ui::ArchiveState::deferred(location.clone()));
        navigation.sides[0].tabs.activate(1);
        assert!(navigation.current(0).is_none() && navigation.location(0).is_none());
        assert!(navigation.pane(0).current().is_none());
        assert_eq!(navigation.pane(0).selected_entries().count(), 0);
        navigation.move_tab((0, 1), (1, 0));
        let tab = navigation.sides[1].tabs.active();
        assert!(tab.pending.is_none() && tab.pane.is_empty());
        assert_eq!(tab.persisted_path(), Some(r"C:\owned".into()));
        assert_eq!(
            tab.provider_location(),
            Some(Location::Archive(location.clone()))
        );
        navigation.close_tab(1, 0);
        assert_eq!(navigation.closed.pop(), Some(Location::Archive(location)));
        assert_eq!(navigation.location(1), Some("other".into()));
    }

    #[test]
    fn a_second_window_has_its_own_tabs_and_shares_recent_folders() {
        let saved = session::Session {
            split: true,
            ..Default::default()
        };
        let mut navigation =
            Navigation::from_session([side(&["main"], 1), side(&["main right"], 2)], &saved);
        navigation.recent.push(PathBuf::from("shared"));
        let mut window = WindowNav::new(side(&["second"], 3), side(&["second right"], 4));
        navigation.swap_window(&mut window);
        assert_eq!(navigation.location(0), Some("second".into()));
        assert!(!navigation.split, "a new window starts with one pane");
        assert_eq!(navigation.recent, [PathBuf::from("shared")]);
        navigation.close_tab(0, 0);
        navigation.swap_window(&mut window);
        assert_eq!(navigation.location(0), Some("main".into()));
        assert!(navigation.split && navigation.closed.is_empty());
        assert_eq!(Navigation::window_sides(&window)[0].tabs.len(), 1);
        assert_eq!(window.visible_sides_mut().count(), 1);
    }

    #[test]
    fn cross_side_tab_move_retains_lazy_state_and_activates_the_original_tab() {
        let saved = session::Session {
            split: true,
            ..Default::default()
        };
        let mut navigation =
            Navigation::from_session([side(&["first", "second"], 1), side(&["third"], 3)], &saved);
        navigation.move_tab((0, 1), (1, 0));
        assert_eq!(navigation.location(0), Some("first".into()));
        assert_eq!(navigation.location(1), Some("second".into()));
        assert_eq!(navigation.sides[1].tabs.active().id, 2);
        assert!(navigation.sides[1].tabs.active().pending.is_some());
        assert_eq!(navigation.sides[1].tabs.len(), 2);
        assert_eq!(navigation.active, 1);
        assert!(navigation.closed.is_empty());
    }

    #[test]
    fn closing_last_left_tab_preserves_the_right_side_and_existing_reopen_history() {
        let saved = session::Session {
            split: true,
            ..Default::default()
        };
        let mut navigation =
            Navigation::from_session([side(&["first", "second"], 1), side(&["third"], 3)], &saved);
        navigation.close_tab(0, 1);
        navigation.close_tab(0, 0);
        assert!(!navigation.split);
        assert_eq!(navigation.active, 0);
        assert_eq!(navigation.location(0), Some("third".into()));
        assert_eq!(navigation.location(1), Some("first".into()));
        assert_eq!(
            navigation.closed.pop(),
            Some(lucis_rover_core::provider::Location::Filesystem(
                "second".into()
            ))
        );
    }

    #[test]
    fn restored_navigation_constrains_inactive_side_and_invalid_split_geometry() {
        let saved = session::Session {
            split: false,
            split_ratio: f32::NAN,
            active_side: 12,
            recent: vec!["remembered".into()],
            ..Default::default()
        };
        let navigation =
            Navigation::from_session([side(&["first"], 1), side(&["second"], 2)], &saved);
        assert_eq!(navigation.visible_sides(), 0..1);
        assert_eq!(navigation.active, 0);
        assert!(navigation.split_ratio.is_finite());
        assert_eq!(navigation.recent, saved.recent);
        let saved = session::Session {
            split: true,
            split_ratio: 0.7,
            ..saved
        };
        let navigation = Navigation::from_session(navigation.sides, &saved);
        assert_eq!(navigation.visible_sides(), 0..2);
        assert_eq!(navigation.active, 1);
        assert_eq!(navigation.split_ratio, 0.7);
    }
}
