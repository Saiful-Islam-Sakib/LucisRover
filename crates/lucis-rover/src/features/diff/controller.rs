//! Application integration for the feature's bounded state and view outcomes.

use super::{state::*, view};
use crate::{app::App, theme::Theme, ui::repaint::wake};
use std::path::PathBuf;

impl App {
    /// "Compare files": two selected files, one selected in each pane, a file and its namesake in
    /// the other pane, or the file picked earlier with "Compare files" and the selected one.
    pub(crate) fn compare_files(&mut self, s: usize) {
        if self.file_diff_saving() {
            self.notify("A file comparison is saving. Wait before opening another comparison.");
            return;
        }
        let files = |side: usize| -> Vec<PathBuf> {
            self.pane(side)
                .selected_entries()
                .filter(|e| !e.is_dir)
                .map(|e| e.path.clone())
                .collect()
        };
        let mine = files(s);
        let other = if self.navigation.split {
            files(1 - s)
        } else {
            Vec::new()
        };
        let ordered = |a: PathBuf, b: PathBuf| if s == 0 { (a, b) } else { (b, a) };
        let pair = match (mine.as_slice(), other.as_slice()) {
            ([a, b], _) => Some((a.clone(), b.clone())),
            ([a], [b]) => Some(ordered(a.clone(), b.clone())),
            ([a], _) => {
                let twin = self
                    .navigation
                    .split
                    .then(|| self.current(1 - s))
                    .flatten()
                    .and_then(|d| a.file_name().map(|n| d.join(n)))
                    .filter(|p| p.is_file() && p != a);
                if let Some(p) = self
                    .presentation
                    .diff_pick
                    .take()
                    .filter(|p| p != a && p.is_file())
                {
                    Some((p, a.clone()))
                } else if let Some(twin) = twin {
                    Some(ordered(a.clone(), twin))
                } else {
                    self.notify(format!(
                        "Picked \"{}\". Now right-click the second file and choose Compare with.",
                        name(a)
                    ));
                    self.presentation.diff_pick = Some(a.clone());
                    return;
                }
            }
            _ => None,
        };
        let (a, b) = pair.unzip();
        self.presentation.diff_pick = None;
        self.features.file_diff = Some(FileDiff::new(
            a,
            b,
            &wake(&self.ctx),
            Theme::get(&self.ctx).dark,
        ));
    }

    pub(crate) fn compare_files_for(&mut self, a: PathBuf, b: PathBuf, from_compare: bool) {
        if self.file_diff_saving() {
            self.notify("A file comparison is saving. Wait before opening another comparison.");
            return;
        }
        let mut d = FileDiff::new(
            Some(a),
            Some(b),
            &wake(&self.ctx),
            Theme::get(&self.ctx).dark,
        );
        d.back_to_compare = from_compare;
        self.features.file_diff = Some(d);
    }

    pub(crate) fn file_diff_window(&mut self, ctx: &egui::Context) {
        let env = view::Env {
            quit_modal: self.features.ops.confirm_quit,
            mutation_reason: self.mutation_reason(crate::app::Mutation::ComparisonSave),
        };
        if let Some(d) = &mut self.features.file_diff
            && let Some(view::Action::Close) = view::show(ctx, d, env)
        {
            self.close_file_diff();
        }
    }

    pub(crate) fn file_diff_saving(&self) -> bool {
        self.features
            .file_diff
            .as_ref()
            .is_some_and(FileDiff::saving)
    }

    pub(crate) fn file_diff_dirty(&self) -> bool {
        self.features
            .file_diff
            .as_ref()
            .is_some_and(FileDiff::dirty)
    }

    pub(crate) fn close_file_diff(&mut self) {
        if self.file_diff_saving() {
            return;
        }
        let Some(d) = self.features.file_diff.take() else {
            return;
        };
        if d.back_to_compare
            && let Some(c) = &mut self.features.compare
        {
            c.reopen(&wake(&self.ctx), d.saved);
        }
    }
}
