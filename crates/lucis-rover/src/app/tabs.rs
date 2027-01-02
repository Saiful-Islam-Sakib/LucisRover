//! Tab construction, lazy listings, folder watchers and recent/view updates.

use super::{App, Tab};
use crate::{session, settings::FolderView, watch::FolderWatch};
use lucis_rover_core::{
    group::GroupBy,
    pane::{LoadState, Pane},
    sort::SortSpec,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Tab ids are unique across every window, so per-tab state (scroll, caches) never mixes.
static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

impl App {
    pub(crate) fn make_tab(&mut self, path: PathBuf, lazy: bool) -> Tab {
        let mut tab = self.empty_tab();
        if lazy {
            tab.pending = Some(path);
        } else {
            tab.pane.navigate(path);
        }
        tab
    }

    pub(crate) fn make_archive_tab(
        &mut self,
        location: lucis_rover_core::provider::ArchiveLocation,
    ) -> Tab {
        let mut tab = self.empty_tab();
        tab.archive = Some(crate::archive_ui::ArchiveState::deferred(location));
        tab
    }

    pub(crate) fn restored_tab(
        &mut self,
        path: PathBuf,
        archive: Option<&lucis_rover_core::provider::ArchiveLocation>,
    ) -> Tab {
        match archive {
            Some(location) => self.make_archive_tab(location.clone()),
            None => self.make_tab(path, true),
        }
    }

    fn empty_tab(&mut self) -> Tab {
        let c = self.ctx.clone();
        let mut pane = Pane::new(move || c.request_repaint());
        pane.set_options(self.view_options());
        Tab {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            pane,
            watch: FolderWatch::new(),
            pending: None,
            seen: None,
            view: self.preferences.settings.default_view,
            view_for: None,
            search: Default::default(),
            archive: None,
        }
    }

    /// Polls listings, starts lazy tabs, follows folder changes, and records recent folders.
    pub(super) fn update_tabs(&mut self) {
        let ctx = self.ctx.clone();
        let visible = self.visible_sides();
        let remember = self.preferences.settings.remember_views;
        let default_view = self.preferences.settings.default_view;
        let mut notices = Vec::new();
        for (si, side) in self.navigation.sides.iter_mut().enumerate() {
            let active = side.tabs.active_index();
            for (ti, tab) in side.tabs.iter_mut().enumerate() {
                let shown = visible.contains(&si) && ti == active;
                if let Some(archive) = &mut tab.archive {
                    if shown {
                        archive.start_deferred(&crate::ui::repaint::wake(&ctx));
                    }
                    notices.extend(archive.poll());
                    continue;
                }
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
                        .and_then(|c| self.navigation.folder_views.iter().find(|(p, _)| p == c));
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
                if shown && !tab.pane.is_listing() && tab.watch.take_due(&ctx) {
                    tab.search.folder_changed(&mut tab.pane);
                    ctx.request_repaint();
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
                        session::push_recent(&mut self.navigation.recent, p);
                        if self.preferences.settings.frequent_folders {
                            session::record_visit(
                                &mut self.navigation.visits,
                                p,
                                session::now_secs(),
                            );
                        }
                        tab.seen = cur;
                    }
                }
            }
        }
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }
}
