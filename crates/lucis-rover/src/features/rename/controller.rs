//! Application integration for the feature's bounded state and view outcomes.

use super::{state::*, view};
use crate::{app::App, jobs::What};
use lucis_rover_ops::{
    batch::{self, Item, Rules},
    exec::Policy,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

impl App {
    /// Opens the dialog for the selection on side `s` (in the order shown).
    pub(crate) fn open_batch_rename(&mut self, s: usize) {
        let items: Vec<Item> = self
            .pane(s)
            .selected_entries()
            .map(|e| Item {
                path: e.path.clone(),
                is_dir: e.is_dir,
                date: e
                    .modified
                    .map(|m| {
                        chrono::DateTime::<chrono::Local>::from(m)
                            .format("%Y-%m-%d")
                            .to_string()
                    })
                    .unwrap_or_default(),
            })
            .collect();
        if items.is_empty() {
            self.notify("Select the files or folders to rename first.");
            return;
        }
        let dirs: HashSet<PathBuf> = items
            .iter()
            .filter_map(|i| i.path.parent().map(Path::to_path_buf))
            .collect();
        self.features.batch = Some(BatchRename {
            side: s,
            items,
            rules: Rules::default(),
            ext_mode: ExtMode::Keep,
            ext_text: String::new(),
            taken: listing(&dirs),
            cache: None,
            focus: 3,
        });
    }

    pub(crate) fn batch_rename_window(&mut self, ctx: &egui::Context) {
        let Some(b) = &mut self.features.batch else {
            return;
        };
        match view::show(ctx, b) {
            Some(view::Action::Close) => self.features.batch = None,
            Some(view::Action::Apply) => self.apply_batch_rename(),
            None => {}
        }
    }

    fn apply_batch_rename(&mut self) {
        let Some(mut b) = self.features.batch.take() else {
            return;
        };
        let Ok(previews) = b.preview().clone() else {
            self.features.batch = Some(b);
            return;
        };
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let steps = batch::steps(&previews, salt);
        if steps.is_empty() {
            self.features.batch = Some(b);
            return;
        }
        let count = previews
            .iter()
            .filter(|p| p.status == batch::Status::Ok)
            .count();
        let folder = b.items[0]
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        self.start_steps(
            What::BatchRename {
                count,
                folder,
                side: b.side,
            },
            steps,
            Policy::Skip,
        );
    }
}
