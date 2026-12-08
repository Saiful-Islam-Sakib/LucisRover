//! Tab construction, lazy listings, folder watchers and recent/view updates.

use super::{App, Tab};
use crate::{session, settings::FolderView, watch::FolderWatch};
use lucis_rover_core::{
    group::GroupBy,
    pane::{LoadState, Pane},
    sort::SortSpec,
};
use std::path::{Path, PathBuf};

impl App {
    pub(crate) fn make_tab(&mut self, path: PathBuf, lazy: bool) -> Tab {
        let c = self.ctx.clone();
        let mut pane = Pane::new(move || c.request_repaint());
        pane.set_options(self.view_options());
        let pending = if lazy {
            Some(path)
        } else {
            pane.navigate(path);
            None
        };
        self.next_tab_id += 1;
        Tab {
            id: self.next_tab_id,
            pane,
            watch: FolderWatch::new(),
            pending,
            seen: None,
            view: self.settings.default_view,
            view_for: None,
            search: Default::default(),
        }
    }

    /// Polls listings, starts lazy tabs, follows folder changes, and records recent folders.
    pub(super) fn update_tabs(&mut self) {
        let ctx = self.ctx.clone();
        let visible = self.visible_sides();
        let remember = self.settings.remember_views;
        let default_view = self.settings.default_view;
        let notices = self.git.begin_frame();
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
        if self.settings.git_status {
            let wake = crate::ui::repaint::wake(&ctx);
            for si in visible.clone() {
                let side = &self.sides[si];
                if let Some(p) = side.tabs.active().pane.current()
                    && let Err(error) = self.git.request(p, &wake)
                {
                    self.notify(error);
                }
            }
        }
        self.git.end_frame();
        for (si, side) in self.sides.iter_mut().enumerate() {
            let active = side.tabs.active_index();
            for (ti, tab) in side.tabs.iter_mut().enumerate() {
                let shown = visible.contains(&si) && ti == active;
                if shown && let Some(p) = tab.pending.take() {
                    tab.pane.navigate(p);
                }
                tab.pane.poll();
                let cur = tab
                    .pane
                    .current()
                    .filter(|p| !lucis_rover_core::path::is_page(p));
                if remember && cur.is_some() && cur != tab.view_for.as_deref() {
                    let cur = cur.map(Path::to_path_buf);
                    let saved = cur
                        .as_ref()
                        .and_then(|c| self.folder_views.iter().find(|(p, _)| p == c));
                    let v = saved.map(|(_, v)| *v).unwrap_or(FolderView {
                        sort: SortSpec::default(),
                        group: GroupBy::None,
                        view: default_view,
                    });
                    tab.pane.set_sort(v.sort);
                    tab.pane.set_group_by(v.group);
                    tab.view = v.view;
                    tab.view_for = cur;
                }
                if tab.pending.is_none() {
                    let folder = tab
                        .pane
                        .current()
                        .filter(|p| !lucis_rover_core::path::is_page(p));
                    tab.watch.follow(folder, &ctx);
                }
                // Hidden tabs keep the change flag and refresh once they're shown again.
                if shown
                    && !matches!(tab.pane.state(), LoadState::Loading)
                    && tab.watch.take_due(&ctx)
                {
                    tab.pane.refresh();
                }
                let cur = tab
                    .pane
                    .current()
                    .filter(|p| !lucis_rover_core::path::is_page(p));
                if cur.is_some() && cur != tab.seen.as_deref() {
                    let cur = cur.map(Path::to_path_buf);
                    if matches!(tab.pane.state(), LoadState::Ready { .. })
                        && let Some(p) = &cur
                    {
                        session::push_recent(&mut self.recent, p);
                        if self.settings.frequent_folders {
                            session::record_visit(&mut self.visits, p, session::now_secs());
                        }
                        tab.seen = cur;
                    }
                }
            }
        }
    }
}
