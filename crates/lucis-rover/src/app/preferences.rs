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
        let s = &self.preferences.settings;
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
        let warning_reenabled = self
            .preferences
            .applied
            .as_ref()
            .is_some_and(|settings| !settings.warn_long_paths)
            && self.preferences.settings.warn_long_paths;
        if warning_reenabled {
            self.preferences.settings.long_paths_offered = false;
            if matches!(self.services.components.state.long_paths, Some(Ok(false))) {
                self.preferences.settings.long_paths_offered = true;
                self.notify(
                    "Windows' system-wide long-path support is off, so external programs may fail on paths over 260 characters. Review Settings › Components to change that Windows setting.",
                );
            }
        }
        let cloud_was_enabled = self
            .preferences
            .applied
            .as_ref()
            .map(|settings| settings.cloud_enabled);
        let changed = self.preferences.applied.as_ref() != Some(&self.preferences.settings);
        let limits = self.preferences.settings.history_limits();
        if self
            .preferences
            .applied
            .as_ref()
            .map(|a| a.history_limits())
            != Some(limits)
            && self.features.ops.journal.set_limits(limits)
            && let Err(error) = self.save_operation_history()
        {
            self.notify(format!(
                "The shortened undo history couldn't be saved: {error}"
            ));
        }
        self.features
            .cloud
            .set_connections_enabled(self.preferences.settings.cloud_enabled);
        if cloud_was_enabled == Some(false) && self.preferences.settings.cloud_enabled {
            self.cloud_start();
        }
        if self.preferences.applied.as_ref().map(|a| &a.shortcuts)
            != Some(&self.preferences.settings.shortcuts)
        {
            crate::keymap::install(
                ctx,
                crate::keymap::Keymap::new(&self.preferences.settings.shortcuts),
            );
        }
        let s = &self.preferences.settings;
        let poll = (s.theme == ThemeChoice::System
            || s.accent == crate::settings::AccentSource::Windows)
            && self.preferences.theme_poll.elapsed() >= THEME_POLL;
        if changed || poll {
            self.preferences.theme_poll = Instant::now();
            let dark = Theme::is_dark(s.theme);
            crate::shellmenu::set_dark(dark);
            let want = (s.backdrop, dark);
            if self
                .preferences
                .backdrop
                .is_none_or(|(b, d, _)| (b, d) != want)
            {
                let hwnd = crate::keyhook::main_window();
                let active = crate::chrome::apply_backdrop(hwnd, s.backdrop, dark);
                if !hwnd.0.is_null() {
                    self.preferences.backdrop = Some((s.backdrop, dark, active));
                }
            }
            let active = self.preferences.backdrop.is_some_and(|(_, _, a)| a);
            let theme = Theme::resolve(s, active);
            if changed || theme != Theme::get(ctx) {
                theme.install(ctx);
            }
        }
        if !changed {
            return;
        }
        let s = &self.preferences.settings;
        self.presentation.fonts.set_choice(ctx, s.font, s.icon_set);
        let zoom = s.ui_scale as f32 / 100.0;
        if self
            .preferences
            .applied
            .as_ref()
            .is_none_or(|a| a.ui_scale != s.ui_scale)
        {
            ctx.set_zoom_factor(zoom);
        }
        let listing_changed = self.preferences.applied.as_ref().is_none_or(|a| {
            a.show_hidden != self.preferences.settings.show_hidden
                || a.show_protected != self.preferences.settings.show_protected
        });
        if listing_changed {
            self.services.tree.invalidate();
            self.services.column_cache.invalidate();
        }
        format::set_size_units(self.preferences.settings.size_units);
        format::set_date_style(self.preferences.settings.date_style);
        let options = self.view_options();
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.set_options(options);
            }
        }
        self.plugins_sync();
        self.preferences.applied = Some(self.preferences.settings.clone());
    }

    /// Whether a Windows backdrop material is currently showing.
    pub(crate) fn backdrop_active(&self) -> bool {
        self.preferences.backdrop.is_some_and(|(_, _, a)| a)
    }

    /// Records the active tab's sort, grouping and view for its folder.
    pub(crate) fn remember_view(&mut self, s: usize) {
        if !self.preferences.settings.remember_views {
            return;
        }
        let tab = self.navigation.sides[s].tabs.active();
        let Some(path) = tab.pane.current().map(Path::to_path_buf) else {
            return;
        };
        let view = FolderView {
            sort: tab.pane.sort(),
            group: tab.pane.group_by(),
            view: tab.view,
        };
        session::remember_view(&mut self.navigation.folder_views, &path, view);
    }

    pub(crate) fn set_view(&mut self, s: usize, view: ViewMode) {
        self.navigation.sides[s].tabs.active_mut().view = view;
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
        self.preferences.settings.show_hidden = show;
        self.services.tree.invalidate();
        self.services.column_cache.invalidate();
        let ctx = self.ctx.clone();
        self.apply_settings(&ctx);
    }
}
