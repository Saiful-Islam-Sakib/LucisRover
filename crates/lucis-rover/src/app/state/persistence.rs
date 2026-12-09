//! Compatible persisted snapshots and save scheduling for the window.

use std::time::Instant;

pub(crate) struct Persistence {
    pub(in crate::app) saved_bookmarks: String,
    pub(in crate::app) saved_tags: String,
    pub(in crate::app) saved_workspaces: String,
    pub(in crate::app) saved_settings: String,
    pub(in crate::app) saved_json: String,
    pub(in crate::app) last_save: Instant,
    pub(in crate::app) save_error_shown: bool,
}
