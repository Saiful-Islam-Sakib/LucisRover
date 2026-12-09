//! Session projection and the existing periodic/exit save policy.

use super::App;
use crate::{
    session::{Session, SideState},
    settings::Settings,
};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

pub(super) const SAVE_INTERVAL: Duration = Duration::from_secs(2);

fn save_changed(
    encoded: io::Result<String>,
    saved: &mut String,
    write: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    let json = encoded?;
    if json != *saved {
        write(&json)?;
        *saved = json;
    }
    Ok(())
}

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
        if let Err(e) = save_changed(
            self.preferences.settings.to_json(),
            &mut self.persistence.saved_settings,
            Settings::save_json,
        ) && !self.persistence.save_error_shown
        {
            self.persistence.save_error_shown = true;
            self.notify(format!("Couldn't save settings: {e}"));
        }
        if let Err(e) = save_changed(
            self.features.bookmarks.to_json(),
            &mut self.persistence.saved_bookmarks,
            crate::bookmarks::Bookmarks::save_json,
        ) && !self.persistence.save_error_shown
        {
            self.persistence.save_error_shown = true;
            self.notify(format!("Couldn't save bookmarks: {e}"));
        }
        if let Err(e) = save_changed(
            self.features.tags.to_json(),
            &mut self.persistence.saved_tags,
            crate::tags::Tags::save_json,
        ) && !self.persistence.save_error_shown
        {
            self.persistence.save_error_shown = true;
            self.notify(format!("Couldn't save tags: {e}"));
        }
        self.autosave_workspace();
        if let Err(e) = save_changed(
            self.features.workspaces.to_json(),
            &mut self.persistence.saved_workspaces,
            crate::workspaces::Workspaces::save_json,
        ) && !self.persistence.save_error_shown
        {
            self.persistence.save_error_shown = true;
            self.notify(format!("Couldn't save workspaces: {e}"));
        }
        if let Err(e) = save_changed(
            self.session().to_json(),
            &mut self.persistence.saved_json,
            Session::save_json,
        ) && !self.persistence.save_error_shown
        {
            self.persistence.save_error_shown = true;
            self.notify(format!("Couldn't save tabs: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_failure_never_publishes_empty_output_or_advances_the_saved_snapshot() {
        let mut saved = "existing snapshot".to_owned();
        let error = save_changed(
            Err(io::Error::new(io::ErrorKind::InvalidData, "invalid path")),
            &mut saved,
            |_| panic!("Invalid data must not reach the configuration writer"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(saved, "existing snapshot");
        let mut written = None;
        save_changed(Ok("valid snapshot".to_owned()), &mut saved, |json| {
            written = Some(json.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(written.as_deref(), Some("valid snapshot"));
        assert_eq!(saved, "valid snapshot");
    }
}
