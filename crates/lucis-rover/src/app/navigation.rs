//! Folder/file activation, tab navigation and external-open policy.

use super::App;
use crate::{services::external_launch::Request, settings::OpenFolders};
use lucis_rover_core::path::display_path;
use std::path::{Path, PathBuf};

pub(super) const MAX_OPEN_AT_ONCE: usize = 32;

pub(super) const MAX_CLOSED: usize = 25;

impl App {
    // ---- tabs and navigation --------------------------------------------------

    pub(crate) fn navigate(&mut self, side: usize, path: PathBuf) {
        self.sides[side].address = None;
        if self.open_outside(&path) {
            return;
        }
        self.pane_mut(side).navigate(path);
    }

    /// Opens `path` in a new tab next to the active one.
    pub(crate) fn open_tab(&mut self, side: usize, path: PathBuf, activate: bool) {
        if self.open_outside(&path) {
            return;
        }
        let tab = self.make_tab(path, false);
        self.sides[side].tabs.insert_after_active(tab, activate);
    }

    pub(crate) fn close_tab(&mut self, side: usize, index: usize) {
        if let Some(tab) = self.sides[side].tabs.close(index) {
            if let Some(p) = tab.path() {
                self.closed.push(p.to_path_buf());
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

    /// Moves a tab within or between sides (drag and drop).
    pub(crate) fn move_tab(&mut self, from: (usize, usize), to: (usize, usize)) {
        if from.0 == to.0 {
            self.sides[from.0].tabs.move_tab(from.1, to.1);
        } else if let Some(tab) = self.sides[from.0].tabs.close(from.1) {
            self.sides[to.0].tabs.insert(to.1, tab, true);
            self.active = to.0;
        }
    }

    /// Enter / double-click: open the folder under the cursor, or open the selected files.
    pub(crate) fn activate(&mut self, side: usize) {
        if let Some(e) = self.pane(side).cursor_entry() {
            if e.is_dir {
                let p = e.path.clone();
                self.open_folder(side, p);
                return;
            }
            if crate::archive::is_supported(&e.path) {
                self.open_archive(e.path.clone());
                return;
            }
        }
        let files: Vec<PathBuf> = self
            .pane(side)
            .selected_entries()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if files.len() > MAX_OPEN_AT_ONCE {
            self.notify(format!(
                "Select at most {MAX_OPEN_AT_ONCE} files to open at once."
            ));
            return;
        }
        self.open_files(files);
    }

    /// Opens a folder from the file list, honoring the "Open each folder in…" setting.
    pub(crate) fn open_folder(&mut self, side: usize, path: PathBuf) {
        match self.settings.open_folders {
            OpenFolders::SameTab => self.navigate(side, path),
            OpenFolders::NewTab => self.open_tab(side, path, true),
            OpenFolders::NewWindow => {
                self.launch_external(vec![Request::Window(path)]);
            }
        }
    }

    pub(crate) fn open_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.launch_external(files.into_iter().map(Request::File).collect());
    }

    pub(super) fn open_with_selected(&mut self, side: usize) {
        let selected: Vec<_> = self.pane(side).selected_entries().collect();
        let path = match selected.as_slice() {
            [entry] if !entry.is_dir => entry.path.clone(),
            [] => {
                self.notify("Select one file to choose an application.");
                return;
            }
            [_] => {
                self.notify("Open with works with files, not folders.");
                return;
            }
            _ => {
                self.notify("Open with works with one file at a time.");
                return;
            }
        };
        self.launch_external(vec![Request::OpenWith(path)]);
    }

    pub(crate) fn is_bookmarked(&self, path: Option<&Path>) -> bool {
        self.bookmarks.contains(path)
    }

    /// Opens a bookmark: folders in the active pane, files with their default app.
    pub(crate) fn open_bookmark(&mut self, path: PathBuf) {
        if path.is_file() {
            self.open_files(vec![path]);
        } else {
            self.navigate(self.active, path);
        }
    }

    pub(crate) fn begin_address_edit(&mut self, side: usize) {
        let text = self
            .location(side)
            .map(|p| display_path(&p))
            .unwrap_or_default();
        self.sides[side].address = Some(text);
        self.sides[side].focus_address = true;
    }
}
