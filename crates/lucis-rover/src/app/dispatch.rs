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
        let s = self.navigation.active;
        match cmd {
            Cmd::Back => self.pane_mut(s).back(1),
            Cmd::Forward => self.pane_mut(s).forward(1),
            Cmd::Up => self.pane_mut(s).up(),
            Cmd::Refresh => {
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
            Cmd::EditAddress => self.begin_address_edit(s),
            Cmd::Filter => self.navigation.sides[s].focus_filter = true,
            Cmd::ToggleHidden => self.set_show_hidden(!self.preferences.settings.show_hidden),
            Cmd::OpenSettings => self.presentation.settings_open = !self.presentation.settings_open,
            Cmd::ViewDetails => self.set_view(s, ViewMode::Details),
            Cmd::ViewSmallIcons => self.set_view(s, ViewMode::SmallIcons),
            Cmd::ViewMediumIcons => self.set_view(s, ViewMode::MediumIcons),
            Cmd::ViewLargeIcons => self.set_view(s, ViewMode::LargeIcons),
            Cmd::ViewColumns => self.set_view(s, ViewMode::Columns),
            Cmd::ToggleDetailsPane => {
                self.preferences.settings.details_pane = !self.preferences.settings.details_pane
            }
            Cmd::SelectAll => self.pane_mut(s).select_all(),
            Cmd::NewTab => {
                let p = self.location(s).or_else(dirs::home_dir);
                if let Some(p) = p {
                    self.open_tab(s, p, true);
                }
            }
            Cmd::CloseTab => {
                let i = self.navigation.sides[s].tabs.active_index();
                self.close_tab(s, i);
            }
            Cmd::ReopenTab => match self.navigation.closed.pop() {
                Some(p) => self.open_tab(s, p, true),
                None => self.notify("No recently closed tabs."),
            },
            Cmd::NextTab => self.navigation.sides[s].tabs.cycle(1),
            Cmd::PrevTab => self.navigation.sides[s].tabs.cycle(-1),
            Cmd::OpenInNewTab => {
                let dirs: Vec<PathBuf> = self
                    .pane(s)
                    .selected_entries()
                    .filter(|e| e.is_dir)
                    .map(|e| e.path.clone())
                    .take(MAX_OPEN_AT_ONCE)
                    .collect();
                for p in dirs.into_iter().rev() {
                    self.open_tab(s, p, false);
                }
            }
            Cmd::ToggleSplit => {
                self.navigation.split = !self.navigation.split;
                self.navigation.active = if self.navigation.split { 1 } else { 0 };
            }
            Cmd::SwitchSide => {
                if self.navigation.split {
                    self.navigation.active = 1 - self.navigation.active;
                } else {
                    self.navigation.split = true;
                    self.navigation.active = 1;
                }
            }
            Cmd::ShowInOtherSide => {
                if let Some(p) = self.location(s) {
                    self.navigation.split = true;
                    self.navigate(1 - s, p);
                }
            }
            Cmd::SwapSides => {
                if self.navigation.split {
                    self.navigation.sides.swap(0, 1);
                    self.navigation.active = 1 - self.navigation.active;
                }
            }
            Cmd::ToggleFavorite => {
                if let Some(p) = self.current(s) {
                    let at = self.presentation.star_rect;
                    self.edit_bookmark(p, at);
                }
            }
            Cmd::Terminal => {
                if let Some(dir) = self.current(s) {
                    self.launch_external(vec![Request::Terminal(dir)]);
                }
            }
            Cmd::CommandPalette => {
                self.presentation.palette = Some(Palette::new(PaletteMode::Commands))
            }
            Cmd::GoTo => self.presentation.palette = Some(Palette::new(PaletteMode::GoTo)),
            Cmd::OpenStorage => self.open_storage(),
            Cmd::RunAsAdmin => self.run_as_admin(s),
            Cmd::GoNetwork => self.navigate(s, lucis_rover_core::path::network()),
            Cmd::MapNetworkDrive => self.open_map_dialog(None),
            Cmd::AddCloudConnection => self.open_cloud_dialog(None),
            Cmd::DisconnectNetworkDrive => self.features.network.disconnect_open = true,
            Cmd::AddNetworkLocation => self.open_place_dialog(None),
            Cmd::Search => self.open_search(),
            Cmd::QuickLook => self.open_quick_look(),
            Cmd::OpenWith => self.open_with_selected(s),
            Cmd::BrowseArchive => {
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
            Cmd::CompressZip => self.compress_selected(s),
            Cmd::CompressAs => self.compress_as(s),
            Cmd::ExtractAll => self.extract_selected(s),
            Cmd::EjectCurrent => self.eject_current(),
            Cmd::MountImage => {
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
            Cmd::CopyPath | Cmd::CopyName => {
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
            Cmd::Reveal => {
                let target = self
                    .pane(s)
                    .selected_entries()
                    .next()
                    .map(|e| e.path.clone())
                    .or_else(|| self.current(s));
                if let Some(p) = target
                    && let Err(e) = win::reveal_in_explorer(&p)
                {
                    self.notify(format!("Couldn't start Explorer: {e}"));
                }
            }
            Cmd::CopyItems => self.clipboard_put(s, false),
            Cmd::CutItems => self.clipboard_put(s, true),
            Cmd::Paste => self.paste(s),
            Cmd::Trash => self.trash_selected(s, !self.preferences.settings.use_recycle_bin),
            Cmd::DeletePermanently => self.trash_selected(s, true),
            Cmd::Rename => self.begin_rename(s),
            Cmd::BatchRename => self.open_batch_rename(s),
            Cmd::FindDuplicates => self.open_find_duplicates(s),
            Cmd::DiskUsage => self.open_disk_usage(s),
            Cmd::CompareFolders => self.open_compare(),
            Cmd::CompareFiles => self.compare_files(s),
            Cmd::Checksums => self.open_checksums(s),
            Cmd::AddToBasket => self.add_selection_to_basket(s),
            Cmd::BasketCopyHere => self.basket_here(s, lucis_rover_ops::plan::Kind::Copy),
            Cmd::BasketMoveHere => self.basket_here(s, lucis_rover_ops::plan::Kind::Move),
            Cmd::ClearBasket => self.features.basket.clear(),
            Cmd::SaveSearch => self.save_search_dialog(s),
            Cmd::ComparePanes => self.toggle_compare_panes(),
            Cmd::SaveWorkspace => self.ws_dialog(None),
            Cmd::ToggleTerminal => self.toggle_terminal(),
            Cmd::CloseWorkspace => self.close_workspace(),
            Cmd::NewFolder => self.new_folder(s),
            Cmd::Undo => self.undo_last(),
            Cmd::Redo => self.redo_last(),
            Cmd::Duplicate => self.duplicate(s),
            Cmd::CreateSymlink => self.make_links(s, LinkKind::Symbolic, false),
            Cmd::CreateHardLink => self.make_links(s, LinkKind::Hard, false),
            Cmd::CreateJunction => self.make_links(s, LinkKind::Junction, false),
            Cmd::PasteSymlink => self.make_links(s, LinkKind::Symbolic, true),
            Cmd::PasteHardLink => self.make_links(s, LinkKind::Hard, true),
            Cmd::PasteJunction => self.make_links(s, LinkKind::Junction, true),
            Cmd::CopyToOther => self.send_to_other_side(s, lucis_rover_ops::plan::Kind::Copy),
            Cmd::MoveToOther => self.send_to_other_side(s, lucis_rover_ops::plan::Kind::Move),
            Cmd::RescanDrives => self.rescan_devices(),
            Cmd::Properties => {
                let mut paths = self.selected_paths(s);
                if paths.is_empty() {
                    paths.extend(self.current(s));
                }
                self.open_properties(paths);
            }
            Cmd::FolderProperties => {
                let paths = self.current(s).into_iter().collect();
                self.open_properties(paths);
            }
            Cmd::WindowsProperties | Cmd::ShellMenu | Cmd::FolderShellMenu => {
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
