//! Existing command routing and native menu targets.

use super::{App, navigation::MAX_OPEN_AT_ONCE};
use crate::{
    commands::Cmd,
    palette::{Palette, PaletteMode},
    services::{external_launch::Request, operation_changes::Changes},
    settings::ViewMode,
    win,
};
use eframe::egui;
use lucis_rover_core::path::display_path;
use lucis_rover_ops::step::LinkKind;
use std::path::PathBuf;

impl App {
    // ---- commands -------------------------------------------------------------

    pub(crate) fn run(&mut self, cmd: Cmd) {
        let side = self.navigation.active;
        if self.navigation.sides[side].tabs.active().archive.is_some()
            && !crate::commands::info(cmd).enabled(crate::commands::Source::Toolbar {
                directory: false,
                selection: false,
            })
        {
            self.notify(
                "Archive tabs are read-only. Open the containing folder for filesystem actions.",
            );
            return;
        }
        crate::commands::info(cmd).invoke(self, side);
    }

    pub(crate) fn dispatch_back(&mut self, s: usize, _cmd: Cmd) {
        if self.archive_tab_navigation(s, Cmd::Back) {
            return;
        }
        self.pane_mut(s).back(1);
    }

    pub(crate) fn dispatch_forward(&mut self, s: usize, _cmd: Cmd) {
        if self.archive_tab_navigation(s, Cmd::Forward) {
            return;
        }
        self.pane_mut(s).forward(1);
    }

    pub(crate) fn dispatch_up(&mut self, s: usize, _cmd: Cmd) {
        if self.archive_tab_navigation(s, Cmd::Up) {
            return;
        }
        self.pane_mut(s).up();
    }

    pub(crate) fn dispatch_refresh(&mut self, s: usize, _cmd: Cmd) {
        if self.archive_tab_navigation(s, Cmd::Refresh) {
            return;
        }
        if let Some(dir) = self.current(s) {
            self.services.git.refresh(&dir);
            self.services.icons.forget_files(&dir);
            self.folder_sizes_refresh(&dir);
            let mut changes = Changes::default();
            changes.include(&dir);
            self.services.column_cache.invalidate_related(&changes);
            self.services.tree.invalidate_related(&changes);
            self.services.snippets.invalidate_related(&changes);
            self.features.plugins.columns.invalidate_related(&changes);
        } else {
            self.services.icons.clear();
            if let Some(p) = self.location(s) {
                self.refresh_page(&p);
            } else {
                self.load_places();
            }
        }
        let tab = self.navigation.sides[s].tabs.active_mut();
        tab.search.refresh(&mut tab.pane);
        self.ctx.request_repaint();
    }

    pub(crate) fn dispatch_edit_address(&mut self, s: usize, _cmd: Cmd) {
        self.begin_address_edit(s);
    }

    pub(crate) fn dispatch_filter(&mut self, s: usize, _cmd: Cmd) {
        self.navigation.sides[s].focus_filter = true;
    }

    pub(crate) fn dispatch_toggle_hidden(&mut self, _s: usize, _cmd: Cmd) {
        self.set_show_hidden(!self.preferences.settings.show_hidden);
    }

    pub(crate) fn dispatch_open_settings(&mut self, _s: usize, _cmd: Cmd) {
        self.presentation.settings_open = !self.presentation.settings_open;
    }

    pub(crate) fn dispatch_view_details(&mut self, s: usize, _cmd: Cmd) {
        self.set_view(s, ViewMode::Details);
    }

    pub(crate) fn dispatch_view_small_icons(&mut self, s: usize, _cmd: Cmd) {
        self.set_view(s, ViewMode::SmallIcons);
    }

    pub(crate) fn dispatch_view_medium_icons(&mut self, s: usize, _cmd: Cmd) {
        self.set_view(s, ViewMode::MediumIcons);
    }

    pub(crate) fn dispatch_view_large_icons(&mut self, s: usize, _cmd: Cmd) {
        self.set_view(s, ViewMode::LargeIcons);
    }

    pub(crate) fn dispatch_view_columns(&mut self, s: usize, _cmd: Cmd) {
        self.set_view(s, ViewMode::Columns);
    }

    pub(crate) fn dispatch_open_recycle_bin(&mut self, s: usize, _cmd: Cmd) {
        self.navigate(s, lucis_rover_core::path::recycle_bin());
    }

    pub(crate) fn dispatch_toggle_sidebar(&mut self, _s: usize, _cmd: Cmd) {
        let s = &mut self.preferences.settings;
        s.sidebar_collapsed = !s.sidebar_collapsed;
    }

    pub(crate) fn dispatch_toggle_details_pane(&mut self, _s: usize, _cmd: Cmd) {
        self.preferences.settings.details_pane = !self.preferences.settings.details_pane
    }

    pub(crate) fn dispatch_select_all(&mut self, s: usize, _cmd: Cmd) {
        self.pane_mut(s).select_all();
    }

    pub(crate) fn dispatch_new_tab(&mut self, s: usize, _cmd: Cmd) {
        if let Some(location) = self.navigation.sides[s]
            .tabs
            .active()
            .archive
            .as_ref()
            .and_then(|archive| archive.location())
            .cloned()
        {
            self.open_archive_tab(s, location, true);
            return;
        }
        let p = self.location(s).or_else(dirs::home_dir);
        if let Some(p) = p {
            self.open_tab(s, p, true);
        }
    }

    pub(crate) fn dispatch_close_tab(&mut self, s: usize, _cmd: Cmd) {
        let i = self.navigation.sides[s].tabs.active_index();
        self.close_tab(s, i);
    }

    pub(crate) fn dispatch_reopen_tab(&mut self, s: usize, _cmd: Cmd) {
        match self.navigation.closed.pop() {
            Some(lucis_rover_core::provider::Location::Filesystem(path)) => {
                self.open_tab(s, path, true)
            }
            Some(lucis_rover_core::provider::Location::Archive(location)) => {
                self.open_archive_tab(s, location, true)
            }
            None => self.notify("No recently closed tabs."),
        };
    }

    pub(crate) fn dispatch_next_tab(&mut self, s: usize, _cmd: Cmd) {
        self.navigation.sides[s].tabs.cycle(1);
    }

    pub(crate) fn dispatch_prev_tab(&mut self, s: usize, _cmd: Cmd) {
        self.navigation.sides[s].tabs.cycle(-1);
    }

    pub(crate) fn dispatch_open_in_new_tab(&mut self, s: usize, _cmd: Cmd) {
        let entries: Vec<_> = self
            .pane(s)
            .selected_entries()
            .filter(|e| e.is_dir || crate::archive::is_supported(&e.path))
            .map(|e| (e.path.clone(), e.is_dir))
            .take(MAX_OPEN_AT_ONCE)
            .collect();
        for (path, directory) in entries.into_iter().rev() {
            if directory {
                self.open_tab(s, path, false);
            } else {
                self.open_archive_tab(
                    s,
                    lucis_rover_core::provider::ArchiveLocation::root(path),
                    false,
                );
            }
        }
    }

    pub(crate) fn dispatch_toggle_split(&mut self, _s: usize, _cmd: Cmd) {
        self.navigation.split = !self.navigation.split;
        self.navigation.active = if self.navigation.split { 1 } else { 0 };
    }

    pub(crate) fn dispatch_switch_side(&mut self, _s: usize, _cmd: Cmd) {
        if self.navigation.split {
            self.navigation.active = 1 - self.navigation.active;
        } else {
            self.navigation.split = true;
            self.navigation.active = 1;
        }
    }

    pub(crate) fn dispatch_show_in_other_side(&mut self, s: usize, _cmd: Cmd) {
        if let Some(location) = self.navigation.sides[s]
            .tabs
            .active()
            .archive
            .as_ref()
            .and_then(|archive| archive.location())
            .cloned()
        {
            self.navigation.split = true;
            self.open_archive_tab(1 - s, location, true);
            return;
        }
        if let Some(p) = self.location(s) {
            self.navigation.split = true;
            self.navigate(1 - s, p);
        }
    }

    pub(crate) fn dispatch_swap_sides(&mut self, _s: usize, _cmd: Cmd) {
        if self.navigation.split {
            self.navigation.sides.swap(0, 1);
            self.navigation.active = 1 - self.navigation.active;
        }
    }

    pub(crate) fn dispatch_toggle_favorite(&mut self, s: usize, _cmd: Cmd) {
        if let Some(p) = self.current(s) {
            let at = self.presentation.star_rect;
            self.edit_bookmark(p, at);
        }
    }

    pub(crate) fn dispatch_terminal(&mut self, s: usize, _cmd: Cmd) {
        if let Some(dir) = self.current(s) {
            self.launch_external(vec![Request::Terminal(dir)]);
        }
    }

    pub(crate) fn dispatch_command_palette(&mut self, _s: usize, _cmd: Cmd) {
        self.presentation.palette = Some(Palette::new(PaletteMode::Commands))
    }

    pub(crate) fn dispatch_go_to(&mut self, _s: usize, _cmd: Cmd) {
        self.presentation.palette = Some(Palette::new(PaletteMode::GoTo));
    }

    pub(crate) fn dispatch_open_storage(&mut self, _s: usize, _cmd: Cmd) {
        self.open_storage();
    }

    pub(crate) fn dispatch_new_window(&mut self, s: usize, _cmd: Cmd) {
        let folder = self.current(s).unwrap_or_else(|| self.startup_folder());
        self.open_window(folder);
    }

    pub(crate) fn dispatch_run_as_admin(&mut self, s: usize, _cmd: Cmd) {
        self.run_as_admin(s);
    }

    pub(crate) fn dispatch_go_network(&mut self, s: usize, _cmd: Cmd) {
        self.navigate(s, lucis_rover_core::path::network());
    }

    pub(crate) fn dispatch_map_network_drive(&mut self, _s: usize, _cmd: Cmd) {
        self.open_map_dialog(None);
    }

    pub(crate) fn dispatch_add_cloud_connection(&mut self, _s: usize, _cmd: Cmd) {
        self.open_cloud_dialog(None);
    }

    pub(crate) fn dispatch_disconnect_network_drive(&mut self, _s: usize, _cmd: Cmd) {
        self.features.network.disconnect_open = true;
    }

    pub(crate) fn dispatch_add_network_location(&mut self, _s: usize, _cmd: Cmd) {
        self.open_place_dialog(None);
    }

    pub(crate) fn dispatch_search(&mut self, _s: usize, _cmd: Cmd) {
        self.open_search();
    }

    pub(crate) fn dispatch_quick_look(&mut self, _s: usize, _cmd: Cmd) {
        self.open_quick_look();
    }

    pub(crate) fn dispatch_open_with(&mut self, s: usize, _cmd: Cmd) {
        self.open_with_selected(s);
    }

    pub(crate) fn dispatch_browse_archive(&mut self, s: usize, _cmd: Cmd) {
        let path = self
            .pane(s)
            .selected_entries()
            .find(|entry| !entry.is_dir && crate::archive::is_supported(&entry.path))
            .map(|entry| entry.path.clone());
        if let Some(path) = path {
            self.open_archive(path);
        } else {
            self.notify("Select an archive (ZIP, 7z, tar…) to browse.");
        }
    }

    pub(crate) fn dispatch_browse_archive_tab(&mut self, s: usize, _cmd: Cmd) {
        let path = self
            .pane(s)
            .selected_entries()
            .find(|entry| !entry.is_dir && crate::archive::is_supported(&entry.path))
            .map(|entry| entry.path.clone());
        match path {
            Some(path) => self.open_archive_tab(
                s,
                lucis_rover_core::provider::ArchiveLocation::root(path),
                true,
            ),
            None => self.notify("Select an archive (ZIP, 7z, tar…) to browse in a tab."),
        }
    }

    pub(crate) fn dispatch_compress_zip(&mut self, s: usize, _cmd: Cmd) {
        self.compress_selected(s);
    }

    pub(crate) fn dispatch_compress_as(&mut self, s: usize, _cmd: Cmd) {
        self.compress_as(s);
    }

    pub(crate) fn dispatch_extract_all(&mut self, s: usize, _cmd: Cmd) {
        self.extract_selected(s);
    }

    pub(crate) fn dispatch_eject_current(&mut self, _s: usize, _cmd: Cmd) {
        self.eject_current();
    }

    pub(crate) fn dispatch_mount_image(&mut self, s: usize, _cmd: Cmd) {
        let path = self
            .pane(s)
            .selected_entries()
            .find(|e| !e.is_dir && win::is_mountable_image(&e.path))
            .map(|e| e.path.clone());
        if let Some(path) = path {
            self.mount_image(path);
        } else {
            self.notify("Select an ISO, VHD, or VHDX image to mount.");
        }
    }

    pub(crate) fn dispatch_copy_path(&mut self, s: usize, cmd: Cmd) {
        let text: Vec<String> = self
            .pane(s)
            .selected_entries()
            .map(|e| {
                if cmd == Cmd::CopyPath {
                    display_path(&e.path)
                } else {
                    e.display_name.clone()
                }
            })
            .collect();
        if text.is_empty() {
            self.notify("Select something to copy first.");
        } else {
            self.ctx.copy_text(text.join("\r\n"));
        }
    }

    pub(crate) fn dispatch_reveal(&mut self, s: usize, _cmd: Cmd) {
        let target = self
            .pane(s)
            .selected_entries()
            .next()
            .map(|e| e.path.clone())
            .or_else(|| self.current(s));
        if let Some(path) = target {
            self.launch_external(vec![Request::Reveal(path)]);
        }
    }

    pub(crate) fn dispatch_copy_items(&mut self, s: usize, _cmd: Cmd) {
        self.clipboard_put(s, false);
    }

    pub(crate) fn dispatch_cut_items(&mut self, s: usize, _cmd: Cmd) {
        self.clipboard_put(s, true);
    }

    pub(crate) fn dispatch_paste(&mut self, s: usize, _cmd: Cmd) {
        self.paste(s);
    }

    pub(crate) fn dispatch_trash(&mut self, s: usize, _cmd: Cmd) {
        self.trash_selected(s, false);
    }

    pub(crate) fn dispatch_delete_permanently(&mut self, s: usize, _cmd: Cmd) {
        self.trash_selected(s, true);
    }

    pub(crate) fn dispatch_rename(&mut self, s: usize, _cmd: Cmd) {
        self.begin_rename(s);
    }

    pub(crate) fn dispatch_batch_rename(&mut self, s: usize, _cmd: Cmd) {
        self.open_batch_rename(s);
    }

    pub(crate) fn dispatch_find_duplicates(&mut self, s: usize, _cmd: Cmd) {
        self.open_find_duplicates(s);
    }

    pub(crate) fn dispatch_disk_usage(&mut self, s: usize, _cmd: Cmd) {
        self.open_disk_usage(s);
    }

    pub(crate) fn dispatch_compare_folders(&mut self, _s: usize, _cmd: Cmd) {
        self.open_compare();
    }

    pub(crate) fn dispatch_compare_files(&mut self, s: usize, _cmd: Cmd) {
        self.compare_files(s);
    }

    pub(crate) fn dispatch_checksums(&mut self, s: usize, _cmd: Cmd) {
        self.open_checksums(s);
    }

    pub(crate) fn dispatch_add_to_basket(&mut self, s: usize, _cmd: Cmd) {
        self.add_selection_to_basket(s);
    }

    pub(crate) fn dispatch_basket_copy_here(&mut self, s: usize, _cmd: Cmd) {
        self.basket_here(s, lucis_rover_ops::plan::Kind::Copy);
    }

    pub(crate) fn dispatch_basket_move_here(&mut self, s: usize, _cmd: Cmd) {
        self.basket_here(s, lucis_rover_ops::plan::Kind::Move);
    }

    pub(crate) fn dispatch_clear_basket(&mut self, _s: usize, _cmd: Cmd) {
        self.features.basket.clear();
    }

    pub(crate) fn dispatch_save_search(&mut self, s: usize, _cmd: Cmd) {
        self.save_search_dialog(s);
    }

    pub(crate) fn dispatch_compare_panes(&mut self, _s: usize, _cmd: Cmd) {
        self.toggle_compare_panes();
    }

    pub(crate) fn dispatch_save_workspace(&mut self, _s: usize, _cmd: Cmd) {
        self.ws_dialog(None);
    }

    pub(crate) fn dispatch_toggle_terminal(&mut self, _s: usize, _cmd: Cmd) {
        self.toggle_terminal();
    }

    pub(crate) fn dispatch_close_workspace(&mut self, _s: usize, _cmd: Cmd) {
        self.close_workspace();
    }

    pub(crate) fn dispatch_new_folder(&mut self, s: usize, _cmd: Cmd) {
        self.new_folder(s);
    }

    pub(crate) fn dispatch_undo(&mut self, _s: usize, _cmd: Cmd) {
        self.undo_last();
    }

    pub(crate) fn dispatch_redo(&mut self, _s: usize, _cmd: Cmd) {
        self.redo_last();
    }

    pub(crate) fn dispatch_duplicate(&mut self, s: usize, _cmd: Cmd) {
        self.duplicate(s);
    }

    pub(crate) fn dispatch_create_symlink(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Symbolic, false);
    }

    pub(crate) fn dispatch_create_hard_link(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Hard, false);
    }

    pub(crate) fn dispatch_create_junction(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Junction, false);
    }

    pub(crate) fn dispatch_paste_symlink(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Symbolic, true);
    }

    pub(crate) fn dispatch_paste_hard_link(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Hard, true);
    }

    pub(crate) fn dispatch_paste_junction(&mut self, s: usize, _cmd: Cmd) {
        self.make_links(s, LinkKind::Junction, true);
    }

    pub(crate) fn dispatch_copy_to_other(&mut self, s: usize, _cmd: Cmd) {
        self.send_to_other_side(s, lucis_rover_ops::plan::Kind::Copy);
    }

    pub(crate) fn dispatch_move_to_other(&mut self, s: usize, _cmd: Cmd) {
        self.send_to_other_side(s, lucis_rover_ops::plan::Kind::Move);
    }

    pub(crate) fn dispatch_rescan_drives(&mut self, _s: usize, _cmd: Cmd) {
        self.rescan_devices();
    }

    pub(crate) fn dispatch_properties(&mut self, s: usize, _cmd: Cmd) {
        let mut paths = self.selected_paths(s);
        if paths.is_empty() {
            paths.extend(self.current(s));
        }
        self.open_properties(paths);
    }

    pub(crate) fn dispatch_folder_properties(&mut self, s: usize, _cmd: Cmd) {
        let paths = self.current(s).into_iter().collect();
        self.open_properties(paths);
    }

    pub(crate) fn dispatch_windows_properties(&mut self, s: usize, cmd: Cmd) {
        let items = matches!(cmd, Cmd::WindowsProperties | Cmd::ShellMenu);
        if let Some(target) = self.shell_target(s, items) {
            use crate::shellmenu::Request;
            self.send_shell(if cmd == Cmd::WindowsProperties {
                Request::Verb {
                    target,
                    verb: "properties",
                }
            } else {
                Request::Menu {
                    target,
                    origin: self.location(s),
                    extended: self.ctx.input(|i| i.modifiers.shift)
                        && !self.presentation.by_keyboard,
                    at: self
                        .presentation
                        .by_keyboard
                        .then(|| self.menu_anchor(s, items)),
                }
            });
        }
    }

    /// Client-area pixel position for a keyboard-opened menu: under the focused item, else the
    /// top of the list.
    pub(super) fn menu_anchor(&self, s: usize, items: bool) -> (i32, i32) {
        let side = &self.navigation.sides[s];
        let p = match side.cursor_rect {
            Some(r) if items && side.rect.contains(r.center()) => {
                r.left_bottom() + egui::vec2(40.0, 0.0)
            }
            _ => side.rect.left_top() + egui::vec2(40.0, 140.0),
        };
        let ppp = self.ctx.pixels_per_point();
        ((p.x * ppp) as i32, (p.y * ppp) as i32)
    }

    /// The selected items (from any number of folders) or else the current folder.
    pub(super) fn shell_target(
        &mut self,
        s: usize,
        items: bool,
    ) -> Option<crate::shellmenu::Target> {
        use crate::shellmenu::Target;
        if items {
            let selected: Vec<PathBuf> = self
                .pane(s)
                .selected_entries()
                .map(|e| e.path.clone())
                .collect();
            if !selected.is_empty() {
                return Some(Target::Items(selected));
            }
        }
        match self.location(s) {
            Some(dir) => Some(Target::Background(dir)),
            None => {
                self.notify("Open a folder first.");
                None
            }
        }
    }
}
