//! Model capture, scheduled saving and adopting other processes' changes to shared files.

use super::App;
use crate::session::{Session, SideState};
use std::time::{Duration, Instant};

const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// The tabs of one side, as the session saves them.
pub(super) fn side_state(s: &super::Side) -> SideState {
    let tabs: Vec<_> = s
        .tabs
        .iter()
        .filter_map(|tab| tab.persisted_path().map(|path| (tab, path)))
        .collect();
    SideState {
        tabs: tabs.iter().map(|(_, path)| path.clone()).collect(),
        active: s.tabs.active_index(),
        searches: tabs
            .iter()
            .map(|(t, _)| {
                if t.search.label.is_some() {
                    t.search.text.clone()
                } else {
                    String::new()
                }
            })
            .collect(),
        archives: if tabs.iter().any(|(tab, _)| tab.archive.is_some()) {
            tabs.iter()
                .map(|(tab, _)| {
                    tab.archive
                        .as_ref()
                        .and_then(|archive| archive.location())
                        .cloned()
                })
                .collect()
        } else {
            Vec::new()
        },
    }
}

impl App {
    pub(super) fn session(&self) -> Session {
        Session {
            version: Session::VERSION,
            sides: self.navigation.sides.iter().map(side_state).collect(),
            split: self.navigation.split,
            split_ratio: self.navigation.split_ratio,
            active_side: self.navigation.active,
            // Bookmarks live in bookmarks.json now.
            favorites: Vec::new(),
            recent: self.navigation.recent.clone(),
            visits: self.navigation.visits.clone(),
            show_hidden: self.preferences.settings.show_hidden,
            folder_views: self.navigation.folder_views.clone(),
            network_places: self.features.network_places.clone(),
            basket: self.features.basket.clone(),
            tool_windows: crate::ui::widgets::placements(&self.ctx),
            place: self.windows.main_place,
            maximized: self.windows.main_maximized,
            windows: self.window_states(),
        }
    }

    pub(super) fn save_session(&mut self, force: bool) {
        if !force && self.persistence.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.persistence.last_save = Instant::now();
        self.persistence
            .settings
            .capture(&self.preferences.settings);
        self.persistence.bookmarks.capture(&self.features.bookmarks);
        self.persistence.tags.capture(&self.features.tags);
        self.autosave_workspace();
        self.persistence
            .workspaces
            .capture(&self.features.workspaces);
        self.persistence.session.capture(&self.session());
        self.refresh_configuration();
        self.save_search_configuration();
    }

    /// Loads what other processes saved and shows it. Runs after capturing, so this window's own
    /// unsaved changes are merged by the save instead of being replaced.
    fn refresh_configuration(&mut self) {
        let p = &mut self.persistence;
        p.settings.refresh();
        p.bookmarks.refresh();
        p.tags.refresh();
        p.workspaces.refresh();
        p.search_folders.refresh();
        p.saved_searches.refresh();
        self.adopt_configuration();
    }

    /// Shows the values merged with or reloaded from other processes. The session isn't taken:
    /// it describes this process's own tabs, and its next capture replaces it.
    fn adopt_configuration(&mut self) {
        let p = &mut self.persistence;
        if let Some(value) = p.settings.take_reloaded(&self.preferences.settings) {
            self.preferences.settings = value;
        }
        if let Some(value) = p.bookmarks.take_reloaded(&self.features.bookmarks) {
            self.features.bookmarks = value;
        }
        if let Some(value) = p.tags.take_reloaded(&self.features.tags) {
            self.features.tags = value;
        }
        if let Some(value) = p.workspaces.take_reloaded(&self.features.workspaces) {
            self.features.workspaces = value;
        }
        if let Some(value) = p
            .search_folders
            .take_reloaded(&self.features.search_folders.list)
        {
            self.features.search_folders.list = value;
        }
        if let Some(value) = p.saved_searches.take_reloaded(&self.features.search.saved) {
            self.features.search.saved = value;
        }
    }

    pub(crate) fn save_search_configuration(&mut self) {
        self.persistence
            .search_folders
            .capture(&self.features.search_folders.list);
        self.persistence
            .saved_searches
            .capture(&self.features.search.saved);
        self.persistence.requested = true;
        self.persistence.drive(&crate::ui::repaint::wake(&self.ctx));
    }

    pub(crate) fn save_operation_queue(&mut self) -> Result<(), String> {
        self.features
            .ops
            .save_queue(|value| self.persistence.queue.save_confirmed(value))
    }

    pub(crate) fn save_operation_history(&mut self) -> Result<(), String> {
        self.features
            .ops
            .save_journal(|value| self.persistence.journal.save_confirmed(value))
    }

    pub(crate) fn prepare_transfer_start(&mut self, i: usize) -> Result<(), String> {
        self.features
            .ops
            .arm_queued(i, |value| self.persistence.queue.save_confirmed(value))
    }

    pub(crate) fn save_linux_mounts(&mut self) -> Result<(), String> {
        self.features
            .storage
            .persist_mounts_using(|value| self.persistence.linux_mounts.save_confirmed(value))
    }

    pub(crate) fn retry_linux_mounts(&mut self) -> Result<(), String> {
        self.persistence.linux_mounts.retry();
        self.save_linux_mounts()
    }

    pub(super) fn poll_configuration(&mut self) {
        let notices = self.persistence.poll(&crate::ui::repaint::wake(&self.ctx));
        self.adopt_configuration();
        self.features.ops.observe_persistence(
            self.persistence.journal.error(),
            self.persistence.queue.error(),
        );
        self.features.storage.observe_persistence(
            self.persistence.linux_mounts.error(),
            !self.persistence.linux_mounts.pending(),
        );
        if self.features.ops.quitting && self.persistence.failed() {
            if self.persistence.explicit_failed() {
                self.cancel_quit();
            } else {
                self.persistence.abandon_failed();
            }
        }
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }
}
