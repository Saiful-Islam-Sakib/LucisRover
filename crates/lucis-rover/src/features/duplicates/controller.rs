//! Application integration for the feature's bounded state and view outcomes.

use super::{state::*, view};
use crate::{app::App, jobs::What, ui::repaint::wake};
use lucis_rover_ops::{exec::Policy, step::Step};
use std::path::PathBuf;

impl App {
    /// Scans the selected folders on side `s`, or the folder it shows when none are selected.
    pub(crate) fn open_find_duplicates(&mut self, s: usize) {
        let mut roots: Vec<PathBuf> = self
            .pane(s)
            .selected_entries()
            .filter(|e| e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if roots.is_empty() {
            match self.pane(s).current() {
                Some(p) if p.is_dir() => roots.push(p.to_path_buf()),
                _ => {
                    self.notify("Open a folder to look for duplicates in.");
                    return;
                }
            }
        }
        let mut d = DupFinder {
            roots,
            min_size: 1,
            include_hidden: false,
            scan: None,
            done: None,
            snapshot: None,
            error: None,
            groups: Vec::new(),
            marked: Vec::new(),
            freed: 0,
        };
        d.start(&wake(&self.ctx));
        self.features.dups = Some(d);
    }

    pub(crate) fn dups_window(&mut self, ctx: &egui::Context) {
        let show_recycle_bin_controls = self.preferences.settings.show_recycle_bin_controls;
        let Some(d) = &mut self.features.dups else {
            return;
        };
        let view::Outcome {
            close,
            trash,
            reveal,
        } = view::show(ctx, d, show_recycle_bin_controls);
        if close {
            self.features.dups = None;
            return;
        }
        if let Some(paths) = trash
            && !paths.is_empty()
        {
            self.start_steps(
                What::Trash(paths.clone()),
                vec![Step::Trash(paths)],
                Policy::Skip,
            );
        }
        if let Some(path) = reveal
            && let Some(dir) = path.parent()
        {
            let s = self.navigation.active;
            self.navigation.sides[s].address = None;
            self.pane_mut(s)
                .navigate_selecting(dir.to_path_buf(), path.clone());
            self.features.dups = None;
        }
    }
}
