//! Session projection and the existing periodic/exit save policy.

use super::App;
use crate::{
    session::{Session, SideState},
    settings::Settings,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) const SAVE_INTERVAL: Duration = Duration::from_secs(2);

impl App {
    // ---- session ----------------------------------------------------------------

    pub(super) fn session(&self) -> Session {
        Session {
            version: Session::VERSION,
            sides: self
                .navigation
                .sides
                .iter()
                .map(|s| SideState {
                    tabs: s
                        .tabs
                        .iter()
                        .filter_map(|t| t.path().map(Path::to_path_buf))
                        .collect(),
                    active: s.tabs.active_index(),
                    searches: s
                        .tabs
                        .iter()
                        .map(|t| {
                            if t.search.label.is_some() {
                                t.search.text.clone()
                            } else {
                                String::new()
                            }
                        })
                        .collect(),
                })
                .collect(),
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
        }
    }

    pub(super) fn save_session(&mut self, force: bool) {
        if !force && self.persistence.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.persistence.last_save = Instant::now();
        let settings = self.preferences.settings.to_json();
        if settings != self.persistence.saved_settings {
            match Settings::save_json(&settings) {
                Ok(()) => self.persistence.saved_settings = settings,
                Err(e) if !self.persistence.save_error_shown => {
                    self.persistence.save_error_shown = true;
                    self.notify(format!("Couldn't save settings: {e}"));
                }
                Err(_) => {}
            }
        }
        let bm = self.features.bookmarks.to_json();
        if bm != self.persistence.saved_bookmarks {
            match crate::bookmarks::Bookmarks::save_json(&bm) {
                Ok(()) => self.persistence.saved_bookmarks = bm,
                Err(e) if !self.persistence.save_error_shown => {
                    self.persistence.save_error_shown = true;
                    self.notify(format!("Couldn't save bookmarks: {e}"));
                }
                Err(_) => {}
            }
        }
        let tags = self.features.tags.to_json();
        if tags != self.persistence.saved_tags {
            match crate::tags::Tags::save_json(&tags) {
                Ok(()) => self.persistence.saved_tags = tags,
                Err(e) if !self.persistence.save_error_shown => {
                    self.persistence.save_error_shown = true;
                    self.notify(format!("Couldn't save tags: {e}"));
                }
                Err(_) => {}
            }
        }
        self.autosave_workspace();
        let ws = self.features.workspaces.to_json();
        if ws != self.persistence.saved_workspaces {
            match crate::workspaces::Workspaces::save_json(&ws) {
                Ok(()) => self.persistence.saved_workspaces = ws,
                Err(e) if !self.persistence.save_error_shown => {
                    self.persistence.save_error_shown = true;
                    self.notify(format!("Couldn't save workspaces: {e}"));
                }
                Err(_) => {}
            }
        }
        let json = self.session().to_json();
        if json == self.persistence.saved_json {
            return;
        }
        match Session::save_json(&json) {
            Ok(()) => self.persistence.saved_json = json,
            Err(e) if !self.persistence.save_error_shown => {
                self.persistence.save_error_shown = true;
                self.notify(format!("Couldn't save tabs: {e}"));
            }
            Err(_) => {}
        }
    }
}
