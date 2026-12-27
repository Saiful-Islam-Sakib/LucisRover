//! Application integration for the feature's bounded state and view outcomes.

use super::{
    state::BookmarkDraft,
    view::{self, BmPopup, Close, WIDTH},
};
use crate::app::App;
use egui::{Pos2, Rect, Vec2};
use std::path::PathBuf;

impl App {
    /// Bookmarks `path` (if it isn't yet) and opens the editor under `anchor`. Pressing the
    /// star again while the editor is open just closes it.
    pub(crate) fn edit_bookmark(&mut self, path: PathBuf, anchor: Rect) {
        if let Some(p) = self.presentation.bm_popup.take() {
            let same = p.state.path == path;
            self.commit_bookmark(p);
            if same {
                return;
            }
        }
        let is_file = path.is_file();
        let state = BookmarkDraft::new(path, &mut self.features.bookmarks);
        let anchor = if anchor.is_finite() && anchor.is_positive() {
            anchor
        } else {
            let c = self.ctx.content_rect();
            Rect::from_center_size(
                Pos2::new(c.center().x + WIDTH / 2.0, c.top() + 80.0),
                Vec2::ZERO,
            )
        };
        self.presentation.bm_popup = Some(BmPopup {
            state,
            anchor,
            opened: self.ctx.cumulative_pass_nr(),
            focus_name: true,
            is_file,
        });
    }

    fn commit_bookmark(&mut self, p: BmPopup) {
        p.state.commit(&mut self.features.bookmarks);
    }

    pub(crate) fn bookmark_popup(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.presentation.bm_popup.take() else {
            return;
        };
        if self.features.bookmarks.find(&p.state.path).is_none() {
            return;
        }
        let folders = self.features.bookmarks.folders();
        let index = self.features.bookmarks.find(&p.state.path).unwrap_or(0);
        let owners: Vec<Option<String>> = (1..=9u8)
            .map(|n| {
                self.features
                    .bookmarks
                    .shortcut_owner(n, index)
                    .map(|b| b.name.clone())
            })
            .collect();

        let close = view::show(ctx, &mut p, &folders, &owners);
        match close {
            None => self.presentation.bm_popup = Some(p),
            Some(Close::Keep) => self.commit_bookmark(p),
            Some(Close::Remove) => {
                p.state.remove(&mut self.features.bookmarks);
                self.notify(format!("Removed bookmark \"{}\"", p.state.draft.name));
            }
        }
    }
}
