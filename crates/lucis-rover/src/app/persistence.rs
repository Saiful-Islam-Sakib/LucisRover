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
            show_hidden: self.settings.show_hidden,
            folder_views: self.navigation.folder_views.clone(),
            network_places: self.network_places.clone(),
            basket: self.basket.clone(),
        }
    }

    pub(super) fn save_session(&mut self, force: bool) {
        if !force && self.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.last_save = Instant::now();
        let settings = self.settings.to_json();
        if settings != self.saved_settings {
            match Settings::save_json(&settings) {
                Ok(()) => self.saved_settings = settings,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save settings: {e}"));
                }
                Err(_) => {}
            }
        }
        let bm = self.bookmarks.to_json();
        if bm != self.saved_bookmarks {
            match crate::bookmarks::Bookmarks::save_json(&bm) {
                Ok(()) => self.saved_bookmarks = bm,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save bookmarks: {e}"));
                }
                Err(_) => {}
            }
        }
        let tags = self.tags.to_json();
        if tags != self.saved_tags {
            match crate::tags::Tags::save_json(&tags) {
                Ok(()) => self.saved_tags = tags,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save tags: {e}"));
                }
                Err(_) => {}
            }
        }
        self.autosave_workspace();
        let ws = self.workspaces.to_json();
        if ws != self.saved_workspaces {
            match crate::workspaces::Workspaces::save_json(&ws) {
                Ok(()) => self.saved_workspaces = ws,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save workspaces: {e}"));
                }
                Err(_) => {}
            }
        }
        let json = self.session().to_json();
        if json == self.saved_json {
            return;
        }
        match Session::save_json(&json) {
            Ok(()) => self.saved_json = json,
            Err(e) if !self.save_error_shown => {
                self.save_error_shown = true;
                self.notify(format!("Couldn't save tabs: {e}"));
            }
            Err(_) => {}
        }
    }
}
