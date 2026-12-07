//! Settings application and remembered folder-view policy.

use super::App;
use crate::{
    session,
    settings::{FolderView, ThemeChoice, ViewMode},
    theme::Theme,
};
use eframe::egui;
use lucis_rover_core::{
    format,
    group::GroupBy,
    pane::ViewOptions,
    sort::{SortOptions, SortSpec},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) const THEME_POLL: Duration = Duration::from_secs(2);

impl App {
    pub(crate) fn view_options(&self) -> ViewOptions {
        let s = &self.settings;
        ViewOptions {
            show_hidden: s.show_hidden,
            show_protected: s.show_protected,
            sort: SortOptions {
                folders_first: s.folders_first,
                natural: s.natural_sort,
            },
        }
    }

    /// Applies changed settings: theme, number formats and every pane's listing options. The
    /// system theme is re-read every couple of seconds so switching Windows' mode follows along.
    pub(crate) fn apply_settings(&mut self, ctx: &egui::Context) {
        let changed = self.applied.as_ref() != Some(&self.settings);
        if self.applied.as_ref().map(|a| &a.shortcuts) != Some(&self.settings.shortcuts) {
            crate::keymap::install(ctx, crate::keymap::Keymap::new(&self.settings.shortcuts));
        }
        let s = &self.settings;
        let poll = (s.theme == ThemeChoice::System
            || s.accent == crate::settings::AccentSource::Windows)
            && self.theme_poll.elapsed() >= THEME_POLL;
        if changed || poll {
            self.theme_poll = Instant::now();
            let dark = Theme::is_dark(s.theme);
            crate::shellmenu::set_dark(dark);
            let want = (s.backdrop, dark);
            if self.backdrop.is_none_or(|(b, d, _)| (b, d) != want) {
                let hwnd = crate::keyhook::main_window();
                let active = crate::chrome::apply_backdrop(hwnd, s.backdrop, dark);
                if !hwnd.0.is_null() {
                    self.backdrop = Some((s.backdrop, dark, active));
                }
            }
            let active = self.backdrop.is_some_and(|(_, _, a)| a);
            let theme = Theme::resolve(s, active);
            if changed || theme != Theme::get(ctx) {
                theme.install(ctx);
            }
        }
        if !changed {
            return;
        }
        let s = &self.settings;
        self.fonts.set_choice(ctx, s.font, s.icon_set);
        let zoom = s.ui_scale as f32 / 100.0;
        if self
            .applied
            .as_ref()
            .is_none_or(|a| a.ui_scale != s.ui_scale)
        {
            ctx.set_zoom_factor(zoom);
        }
        let listing_changed = self.applied.as_ref().is_none_or(|a| {
            a.show_hidden != self.settings.show_hidden
                || a.show_protected != self.settings.show_protected
        });
        if listing_changed {
            self.tree.invalidate();
            self.column_cache.invalidate();
        }
        self.index
            .configure(self.settings.index_enabled, self.settings.index_admin, ctx);
        self.content.configure(
            self.settings.content_index,
            self.index.shared(),
            &self.settings.content_exclude,
            ctx,
        );
        format::set_size_units(self.settings.size_units);
        format::set_date_style(self.settings.date_style);
        let options = self.view_options();
        for side in &mut self.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.set_options(options);
            }
        }
        self.plugins_sync();
        self.applied = Some(self.settings.clone());
    }

    /// Whether a Windows backdrop material is currently showing.
    pub(crate) fn backdrop_active(&self) -> bool {
        self.backdrop.is_some_and(|(_, _, a)| a)
    }

    /// Records the active tab's sort, grouping and view for its folder.
    pub(crate) fn remember_view(&mut self, s: usize) {
        if !self.settings.remember_views {
            return;
        }
        let tab = self.sides[s].tabs.active();
        let Some(path) = tab.pane.current().map(Path::to_path_buf) else {
            return;
        };
        let view = FolderView {
            sort: tab.pane.sort(),
            group: tab.pane.group_by(),
            view: tab.view,
        };
        session::remember_view(&mut self.folder_views, &path, view);
    }

    pub(crate) fn set_view(&mut self, s: usize, view: ViewMode) {
        self.sides[s].tabs.active_mut().view = view;
        self.remember_view(s);
    }

    pub(crate) fn set_sort(&mut self, s: usize, sort: SortSpec) {
        self.pane_mut(s).set_sort(sort);
        self.remember_view(s);
    }

    pub(crate) fn set_group(&mut self, s: usize, by: GroupBy) {
        self.pane_mut(s).set_group_by(by);
        self.remember_view(s);
    }

    pub(crate) fn set_show_hidden(&mut self, show: bool) {
        self.settings.show_hidden = show;
        self.tree.invalidate();
        self.column_cache.invalidate();
        let ctx = self.ctx.clone();
        self.apply_settings(&ctx);
    }
}
