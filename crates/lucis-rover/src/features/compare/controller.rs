//! Application integration for the feature's bounded state and view outcomes.

use super::{state::*, view};
use crate::{app::App, jobs::What, ui::repaint::wake};
use egui::{Rect, Ui};
use lucis_rover_ops::exec::Policy;
use std::{path::PathBuf, time::Duration};

impl App {
    fn compare_roots(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let cur = |s| self.current(s).filter(|p| p.is_dir());
        if self.navigation.split {
            (cur(0), cur(1))
        } else {
            (cur(self.navigation.active), None)
        }
    }

    /// "Compare folders…": opens the compare window, prefilled from the panes.
    pub(crate) fn open_compare(&mut self) {
        if let Some(c) = &mut self.features.compare {
            c.window = true;
            return;
        }
        let (l, r) = self.compare_roots();
        let mut c = Compare::new(l, r);
        c.window = true;
        if !c.left.is_empty() && !c.right.is_empty() {
            c.start(&wake(&self.ctx));
        }
        self.features.compare = Some(c);
    }

    /// "Compare split panes": marks differences between the two panes (toggles).
    pub(crate) fn toggle_compare_panes(&mut self) {
        if let Some(c) = &mut self.features.compare
            && c.inplace
        {
            c.inplace = false;
            if !c.window {
                self.features.compare = None;
            }
            return;
        }
        if !self.navigation.split {
            self.notify("Turn on split view (two panes) to compare them.");
            return;
        }
        let (l, r) = self.compare_roots();
        let c = self
            .features
            .compare
            .get_or_insert_with(|| Compare::new(l.clone(), r.clone()));
        c.inplace = true;
        c.left = l.map(|p| p.display().to_string()).unwrap_or_default();
        c.right = r.map(|p| p.display().to_string()).unwrap_or_default();
        c.start(&wake(&self.ctx));
    }

    /// Per-frame upkeep: results, following the panes, rescanning after a sync.
    pub(crate) fn compare_tick(&mut self) {
        let busy = self.features.ops.active().next().is_some();
        let split = self.navigation.split;
        let (l, r) = self.compare_roots();
        let Some(c) = &mut self.features.compare else {
            return;
        };
        c.poll();
        if c.scan.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(150));
        }
        if c.inplace && !split {
            c.inplace = false;
            if !c.window {
                self.features.compare = None;
                return;
            }
        }
        // Follow changes on disk while the panes are marked.
        let roots = c.roots.clone().filter(|_| c.inplace);
        if roots.as_ref() != c.live.as_ref().map(|w| &w.roots) {
            c.live = roots.map(|r| LiveWatch::new(r, &wake(&self.ctx)));
        }
        if let Some(w) = &mut c.live
            && c.scan.is_none()
            && c.preview.is_none()
            && !busy
            && w.due(&wake(&self.ctx))
        {
            w.dirty_at = None;
            c.start(&wake(&self.ctx));
            c.quiet_scan = true;
        }
        if c.rescan_after_jobs && !busy {
            c.rescan_after_jobs = false;
            c.start(&wake(&self.ctx));
        }
        if c.inplace
            && !c.window
            && let (Some(l), Some(r)) = (l, r)
        {
            let (ls, rs) = (l.display().to_string(), r.display().to_string());
            if ls != c.left || rs != c.right {
                c.left = ls;
                c.right = rs;
                c.start(&wake(&self.ctx));
            }
        }
    }

    /// The bar above split panes while they're being compared.
    pub(crate) fn compare_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(c) = &mut self.features.compare else {
            return;
        };
        match view::bar(ui, c, rect) {
            Some(view::BarAction::Stop) => self.toggle_compare_panes(),
            Some(view::BarAction::Open) => c.window = true,
            None => {}
        }
    }

    pub(crate) fn compare_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.features.compare else {
            return;
        };
        let outcome = view::show(ctx, c);
        let view::Outcome {
            close,
            open_file,
            sync,
            ..
        } = outcome;
        if let Some(rel) = open_file
            && let Some((l, r)) = c.roots.clone()
        {
            // The compare window is modal, so step aside while the files are compared.
            c.window = false;
            self.compare_files_for(l.join(&rel), r.join(&rel), true);
            return;
        }
        if close || (outcome.dismiss && c.preview.is_none()) {
            c.window = false;
            if !c.inplace {
                self.features.compare = None;
            }
            return;
        }
        if outcome.dismiss {
            c.preview = None;
        }
        if let Some(steps) = sync {
            let (l, r) = c.roots.clone().unwrap_or_default();
            let count = steps.len();
            c.preview = None;
            c.rescan_after_jobs = true;
            if count > 0 {
                self.start_steps(
                    What::Sync {
                        left: l,
                        right: r,
                        count,
                    },
                    steps,
                    Policy::Overwrite,
                );
            }
        }
    }
}
