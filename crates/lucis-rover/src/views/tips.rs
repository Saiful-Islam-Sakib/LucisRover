//! Folder-hover adapter; request ownership and bounded summaries belong to the service.

use crate::{app::App, ui::repaint::wake};
use std::path::Path;

pub(crate) use crate::services::folder_tips::FolderTips;

impl App {
    /// Starts computing a folder's tip unless it's cached or underway.
    pub(crate) fn request_folder_tip(&mut self, path: &Path) {
        if let Err(error) = self.services.tips.request(path, &wake(&self.ctx)) {
            self.notify(error);
        }
    }
}
