//! Application integration for the feature's bounded state and view outcomes.

use super::view::{self, Act, DiskUsage};
use crate::{app::App, jobs::What};
use lucis_rover_ops::{exec::Policy, step::Step};
use std::path::{Path, PathBuf};

impl App {
    /// Opens Disk usage for the selected folder on side `s`, or the folder it shows.
    pub(crate) fn open_disk_usage(&mut self, s: usize) {
        let root = self
            .pane(s)
            .selected_entries()
            .find(|e| e.is_dir)
            .map(|e| e.path.clone())
            .or_else(|| {
                self.pane(s)
                    .current()
                    .filter(|p| p.is_dir())
                    .map(Path::to_path_buf)
            });
        match root {
            Some(root) => self.disk_usage_for(root),
            None => self.notify("Open a folder or drive to see what's using its space."),
        }
    }

    pub(crate) fn disk_usage_for(&mut self, root: PathBuf) {
        self.features.disk_usage = Some(DiskUsage::new(
            root,
            self.preferences.settings.disk_usage_sunburst,
            self.preferences.settings.disk_usage_color,
            &self.ctx,
        ));
    }

    pub(crate) fn disk_usage_window(&mut self, ctx: &egui::Context) {
        let show_recycle_bin_controls = self.preferences.settings.show_recycle_bin_controls;
        let Some(d) = &mut self.features.disk_usage else {
            return;
        };
        let Some(act) = view::show(ctx, d, show_recycle_bin_controls) else {
            return;
        };
        let Some(d) = &mut self.features.disk_usage else {
            return;
        };
        match act {
            Act::Close => self.features.disk_usage = None,
            Act::Zoom(p) => d.state.zoom(p),
            Act::Up => d.state.up(),
            Act::Select(p) => d.state.selected = Some(p),
            Act::Rescan => d.state.start(&crate::ui::repaint::wake(ctx)),
            Act::Stop => d.state.stop(),
            Act::Chart(sunburst) => {
                d.sunburst = sunburst;
                d.state.menu = None;
                self.preferences.settings.disk_usage_sunburst = sunburst;
            }
            Act::ColorBy(c) => {
                d.color_by = c;
                self.preferences.settings.disk_usage_color = c;
            }
            Act::Open(path) => self.open_files(vec![path]),
            Act::Reveal(path) => {
                let s = self.navigation.active;
                self.navigation.sides[s].address = None;
                if path.is_dir() {
                    self.open_folder(s, path);
                } else if let Some(dir) = path.parent() {
                    self.pane_mut(s)
                        .navigate_selecting(dir.to_path_buf(), path.clone());
                }
            }
            Act::Trash(p) => {
                if let Some(path) = d.state.path_of(&p) {
                    self.start_steps(
                        What::Trash(vec![path.clone()]),
                        vec![Step::Trash(vec![path])],
                        Policy::Skip,
                    );
                }
            }
        }
    }
}
