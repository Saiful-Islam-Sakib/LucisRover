use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};

use lucis_rover_core::provider::is_filesystem;
use lucis_rover_ops::names::is_within;
use lucis_rover_services::foldersize::POLL_INTERVAL as TICK;

use crate::{services::operation_changes::Changes, settings::ViewMode};

use super::App;

/// Whether folder sizes are worked out for folders in `dir` (local drives only).
fn sized_here(dir: &Path) -> bool {
    is_filesystem(dir)
}

impl App {
    /// Each frame: collects finished sizes, fills them into the panes and queues missing ones.
    pub(crate) fn folder_sizes_tick(&mut self, ctx: &egui::Context) {
        let (arrived, error) = self.services.folder_sizes.take_results();
        if let Some(error) = error {
            self.notify(format!(
                "Folder-size scanning stopped: {error} Refresh to retry."
            ));
        }
        if !self.preferences.settings.folder_sizes {
            self.services.folder_sizes.stop();
            return;
        }
        let due = self
            .presentation
            .folder_sizes_at
            .is_none_or(|t| t.elapsed() >= TICK);
        if !arrived && !due {
            ctx.request_repaint_after(TICK);
            return;
        }
        self.presentation.folder_sizes_at = Some(Instant::now());
        let mut shown = Vec::new();
        let visible = self.navigation.visible_sides();
        let sides = self.navigation.sides.iter_mut().take(visible.end);
        // Every window's folders: the scanner keeps only what it's asked for each tick.
        for side in sides.chain(self.windows.visible_sides_mut()) {
            let tab = side.tabs.active_mut();
            if tab.view != ViewMode::Details
                || !tab.pane.current().is_some_and(sized_here)
                || tab.pane.is_results()
            {
                continue;
            }
            let sizes = &self.services.folder_sizes;
            tab.pane.set_dir_sizes(|p| sizes.get(p));
            let pane = &tab.pane;
            shown.extend(
                (0..pane.len())
                    .map(|i| pane.entry(i))
                    .filter(|e| e.is_dir && !e.is_link)
                    .map(|e| e.path.clone()),
            );
        }
        if let Err(error) = self
            .services
            .folder_sizes
            .want(shown, &crate::ui::repaint::wake(ctx))
        {
            self.notify(format!(
                "Folder-size scanning stopped: {error} Refresh to retry."
            ));
        }
    }

    /// After an operation: sizes of the folders it changed are out of date.
    pub(crate) fn folder_sizes_changed(&mut self, changes: &Changes) {
        let gone = self
            .services
            .folder_sizes
            .forget(|path| changes.affects(path));
        self.presentation.folder_sizes_at = None;
        self.blank_sizes(&gone);
    }

    /// F5 in `dir`: everything below it, and the folders above it, are worked out again.
    pub(crate) fn folder_sizes_refresh(&mut self, dir: &Path) {
        let gone = self
            .services
            .folder_sizes
            .forget(|path| is_within(path, dir) || is_within(dir, path));
        self.presentation.folder_sizes_at = None;
        self.blank_sizes(&gone);
    }

    fn blank_sizes(&mut self, gone: &HashSet<PathBuf>) {
        if gone.is_empty() {
            return;
        }
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.forget_dir_sizes(|p| gone.contains(p));
            }
        }
    }
}
