//! Command registrations shared by dispatch, shortcuts, palette and menus.

use crate::app::App;
use egui::{Key, KeyboardShortcut, Modifiers};

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Keyboard { typing: bool },
    Toolbar { directory: bool, selection: bool },
    Palette,
    Menu,
}

#[derive(Clone, Copy)]
enum Requirement {
    Always,
    Directory,
    Selection,
}

pub struct CmdInfo {
    pub cmd: Cmd,
    pub label: &'static str,
    pub keys: &'static [KeyboardShortcut],
    /// Fires even while a text field has focus.
    pub global: bool,
    handler: fn(&mut App, usize, Cmd),
    toolbar: Requirement,
}

impl CmdInfo {
    pub(crate) fn enabled(&self, source: Source) -> bool {
        match source {
            Source::Keyboard { typing } => self.global || !typing,
            Source::Toolbar {
                directory,
                selection,
            } => match self.toolbar {
                Requirement::Always => true,
                Requirement::Directory => directory,
                Requirement::Selection => selection,
            },
            // These surfaces retain handler feedback instead of silently hiding unmet prerequisites.
            Source::Palette | Source::Menu => true,
        }
    }

    pub(crate) fn invoke(&self, app: &mut App, side: usize) {
        (self.handler)(app, side, self.cmd);
    }
}

const fn k(m: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, key)
}

const NONE: Modifiers = Modifiers::NONE;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT: Modifiers = Modifiers::SHIFT;
const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

macro_rules! commands {
    ($( $name:ident($label:expr, $keys:expr, $global:expr) => $handler:ident, $toolbar:ident; )+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Cmd { $( $name, )+ }

        pub const COMMANDS: &[CmdInfo] = &[
            $( CmdInfo {
                cmd: Cmd::$name,
                label: $label,
                keys: $keys,
                global: $global,
                handler: App::$handler,
                toolbar: Requirement::$toolbar,
            }, )+
        ];
    };
}

commands! {
    CommandPalette("Command palette", &[k(CTRL_SHIFT, Key::P)], true) => dispatch_command_palette, Always;
    ReopenTab("Reopen closed tab", &[k(CTRL_SHIFT, Key::T)], true) => dispatch_reopen_tab, Always;
    PrevTab("Previous tab", &[k(CTRL_SHIFT, Key::Tab), k(CTRL, Key::PageUp)], true) => dispatch_prev_tab, Always;
    CopyPath("Copy path of selected items", &[k(CTRL_SHIFT, Key::C)], false) => dispatch_copy_path, Always;
    Terminal("Open terminal here", &[k(CTRL_SHIFT, Key::Backtick)], true) => dispatch_terminal, Directory;
    SwapSides("Swap left and right panes", &[k(CTRL_SHIFT, Key::U)], true) => dispatch_swap_sides, Always;
    ShowInOtherSide("Show this folder in the other pane", &[k(CTRL_SHIFT, Key::O)], true) => dispatch_show_in_other_side, Always;
    ViewLargeIcons("View: Large icons", &[k(CTRL_SHIFT, Key::Num2)], true) => dispatch_view_large_icons, Always;
    ViewMediumIcons("View: Medium icons", &[k(CTRL_SHIFT, Key::Num3)], true) => dispatch_view_medium_icons, Always;
    ViewSmallIcons("View: Small icons", &[k(CTRL_SHIFT, Key::Num4)], true) => dispatch_view_small_icons, Always;
    ViewColumns("View: Columns", &[k(CTRL_SHIFT, Key::Num5)], true) => dispatch_view_columns, Always;
    ViewDetails("View: Details", &[k(CTRL_SHIFT, Key::Num6)], true) => dispatch_view_details, Always;
    ToggleSidebar("Collapse or expand the sidebar", &[k(CTRL_SHIFT, Key::B)], true) => dispatch_toggle_sidebar, Always;
    ToggleDetailsPane("Show or hide the details pane", &[k(ALT.plus(SHIFT), Key::P)], true) => dispatch_toggle_details_pane, Always;
    Back("Back", &[k(ALT, Key::ArrowLeft), k(NONE, Key::BrowserBack)], true) => dispatch_back, Always;
    Forward("Forward", &[k(ALT, Key::ArrowRight), k(NONE, Key::BrowserForward)], true) => dispatch_forward, Always;
    Up("Up to parent folder", &[k(ALT, Key::ArrowUp)], true) => dispatch_up, Always;
    EditAddress("Edit address", &[k(CTRL, Key::L), k(ALT, Key::D)], true) => dispatch_edit_address, Always;
    Refresh("Refresh", &[k(NONE, Key::F5), k(CTRL, Key::R)], true) => dispatch_refresh, Always;
    Search("Search inside files…", &[k(CTRL_SHIFT, Key::F)], true) => dispatch_search, Always;
    Filter("Search this folder and subfolders", &[k(CTRL, Key::F), k(NONE, Key::F3)], true) => dispatch_filter, Always;
    ToggleHidden("Show or hide hidden files", &[k(CTRL, Key::H)], true) => dispatch_toggle_hidden, Always;
    NewTab("New tab", &[k(CTRL, Key::T)], true) => dispatch_new_tab, Always;
    CloseTab("Close tab", &[k(CTRL, Key::W)], true) => dispatch_close_tab, Always;
    NextTab("Next tab", &[k(CTRL, Key::Tab), k(CTRL, Key::PageDown)], true) => dispatch_next_tab, Always;
    OpenInNewTab("Open selected folder in a new tab", &[k(CTRL, Key::Enter)], false) => dispatch_open_in_new_tab, Always;
    ToggleSplit("Toggle dual pane", &[k(CTRL, Key::Backslash)], true) => dispatch_toggle_split, Always;
    SwitchSide("Switch to the other pane", &[k(NONE, Key::F6)], true) => dispatch_switch_side, Always;
    ToggleFavorite("Bookmark this location", &[k(CTRL, Key::D)], true) => dispatch_toggle_favorite, Always;
    GoTo("Go to folder…", &[k(CTRL, Key::P)], true) => dispatch_go_to, Always;
    OpenStorage("Open storage dashboard", &[], true) => dispatch_open_storage, Always;
    OpenRecycleBin("Open Recycle Bin", &[], true) => dispatch_open_recycle_bin, Always;
    FindDuplicates("Find duplicate files…", &[], true) => dispatch_find_duplicates, Always;
    DiskUsage("Disk usage (treemap)…", &[], true) => dispatch_disk_usage, Always;
    CompareFolders("Compare folders…", &[], true) => dispatch_compare_folders, Always;
    CompareFiles("Compare files…", &[], false) => dispatch_compare_files, Always;
    Checksums("Checksums…", &[], false) => dispatch_checksums, Always;
    Activity("Show activity", &[], false) => dispatch_activity, Always;
    AddToBasket("Add to basket", &[k(CTRL, Key::B)], false) => dispatch_add_to_basket, Always;
    BasketCopyHere("Copy basket items here", &[], true) => dispatch_basket_copy_here, Always;
    BasketMoveHere("Move basket items here", &[], true) => dispatch_basket_move_here, Always;
    ClearBasket("Clear basket", &[], true) => dispatch_clear_basket, Always;
    SaveSearch("Save search as virtual folder…", &[], true) => dispatch_save_search, Always;
    ComparePanes("Compare split panes", &[], true) => dispatch_compare_panes, Always;
    SaveWorkspace("Save tabs as workspace…", &[], true) => dispatch_save_workspace, Always;
    ToggleTerminal("Toggle terminal panel", &[k(CTRL, Key::Backtick)], true) => dispatch_toggle_terminal, Always;
    CloseWorkspace("Close workspace", &[], true) => dispatch_close_workspace, Always;
    QuickLook("Quick Look preview", &[k(NONE, Key::Space)], false) => dispatch_quick_look, Always;
    OpenWith("Open selected file with…", &[], false) => dispatch_open_with, Always;
    BrowseArchive("Browse archive", &[], false) => dispatch_browse_archive, Always;
    BrowseArchiveTab("Browse archive in tab", &[], false) => dispatch_browse_archive_tab, Selection;
    CompressZip("Compress to ZIP file", &[], false) => dispatch_compress_zip, Always;
    CompressAs("Compress to… (7z, tar, …)", &[], false) => dispatch_compress_as, Always;
    ExtractAll("Extract all", &[], false) => dispatch_extract_all, Always;
    EjectCurrent("Safely eject current drive", &[], true) => dispatch_eject_current, Always;
    MountImage("Mount selected ISO/VHD/VHDX", &[], false) => dispatch_mount_image, Always;
    NewFolder("New folder", &[k(CTRL_SHIFT, Key::N)], false) => dispatch_new_folder, Directory;
    DeletePermanently("Delete permanently", &[k(SHIFT, Key::Delete)], false) => dispatch_delete_permanently, Always;
    Trash("Delete", &[k(NONE, Key::Delete)], false) => dispatch_trash, Selection;
    BatchRename("Batch rename…", &[k(CTRL_SHIFT, Key::F2)], false) => dispatch_batch_rename, Always;
    Rename("Rename", &[k(NONE, Key::F2)], false) => dispatch_rename, Selection;
    CopyItems("Copy", &[k(CTRL, Key::C)], false) => dispatch_copy_items, Selection;
    CutItems("Cut", &[k(CTRL, Key::X)], false) => dispatch_cut_items, Selection;
    Paste("Paste", &[k(CTRL, Key::V)], false) => dispatch_paste, Directory;
    Redo("Redo last undone file operation", &[k(CTRL, Key::Y), k(CTRL_SHIFT, Key::Z)], false) => dispatch_redo, Always;
    Undo("Undo last file operation", &[k(CTRL, Key::Z)], false) => dispatch_undo, Always;
    Duplicate("Duplicate", &[], false) => dispatch_duplicate, Always;
    CreateSymlink("Create symbolic link to selected items", &[], false) => dispatch_create_symlink, Always;
    CreateHardLink("Create hard link to selected files", &[], false) => dispatch_create_hard_link, Always;
    CreateJunction("Create junction to selected folders", &[], false) => dispatch_create_junction, Always;
    PasteSymlink("Paste as symbolic link", &[], false) => dispatch_paste_symlink, Always;
    PasteHardLink("Paste as hard link", &[], false) => dispatch_paste_hard_link, Always;
    PasteJunction("Paste as junction", &[], false) => dispatch_paste_junction, Always;
    CopyToOther("Copy to the other pane", &[], false) => dispatch_copy_to_other, Always;
    MoveToOther("Move to the other pane", &[], false) => dispatch_move_to_other, Always;
    CopyName("Copy name of selected items", &[], false) => dispatch_copy_path, Always;
    Reveal("Show in Windows Explorer", &[], false) => dispatch_reveal, Always;
    RescanDrives("Rescan drives", &[], false) => dispatch_rescan_drives, Always;
    OpenSettings("Settings", &[k(CTRL, Key::Comma)], true) => dispatch_open_settings, Always;
    NewWindow("New window", &[k(CTRL, Key::N)], true) => dispatch_new_window, Always;
    RunAsAdmin("Open a new window as administrator", &[], true) => dispatch_run_as_admin, Always;
    SelectAll("Select all", &[k(CTRL, Key::A)], false) => dispatch_select_all, Always;
    Properties("Properties of selected items", &[k(ALT, Key::Enter)], false) => dispatch_properties, Always;
    FolderProperties("Properties of this folder", &[], false) => dispatch_folder_properties, Always;
    WindowsProperties("Windows Properties (Explorer's dialog)", &[], false) => dispatch_windows_properties, Always;
    ShellMenu("Show more options (Windows menu)", &[k(SHIFT, Key::F10)], false) => dispatch_windows_properties, Always;
    FolderShellMenu("Windows menu for this folder", &[], false) => dispatch_windows_properties, Always;
    GoNetwork("Go to Network", &[], true) => dispatch_go_network, Always;
    MapNetworkDrive("Map network drive…", &[], true) => dispatch_map_network_drive, Always;
    DisconnectNetworkDrive("Disconnect network drive…", &[], true) => dispatch_disconnect_network_drive, Always;
    AddNetworkLocation("Add network location…", &[], true) => dispatch_add_network_location, Always;
    AddCloudConnection("Add cloud connection…", &[], true) => dispatch_add_cloud_connection, Always;
}

pub fn info(cmd: Cmd) -> &'static CmdInfo {
    &COMMANDS[cmd as usize]
}

/// Human-readable first shortcut, e.g. "Ctrl+Shift+P", as currently set in Settings.
pub fn shortcut_text(ctx: &egui::Context, cmd: Cmd) -> String {
    crate::keymap::get(ctx)
        .keys(cmd)
        .first()
        .map(|s| ctx.format_shortcut(s))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_keeps_toolbar_context_separate_from_explicit_command_feedback() {
        for directory in [false, true] {
            for selection in [false, true] {
                let toolbar = Source::Toolbar {
                    directory,
                    selection,
                };
                for cmd in [Cmd::NewFolder, Cmd::Paste, Cmd::Terminal] {
                    assert_eq!(info(cmd).enabled(toolbar), directory);
                    assert!(info(cmd).enabled(Source::Palette));
                    assert!(info(cmd).enabled(Source::Menu));
                }
                for cmd in [Cmd::CutItems, Cmd::CopyItems, Cmd::Rename, Cmd::Trash] {
                    assert_eq!(info(cmd).enabled(toolbar), selection);
                    assert!(info(cmd).enabled(Source::Palette));
                    assert!(info(cmd).enabled(Source::Menu));
                }
            }
        }
    }

    #[test]
    fn text_editing_suppresses_item_shortcuts_without_disabling_global_navigation() {
        let typing = Source::Keyboard { typing: true };
        let list = Source::Keyboard { typing: false };
        for cmd in [Cmd::Rename, Cmd::Trash, Cmd::CopyItems, Cmd::SelectAll] {
            assert!(!info(cmd).enabled(typing));
            assert!(info(cmd).enabled(list));
        }
        for cmd in [Cmd::NewTab, Cmd::Filter, Cmd::Refresh, Cmd::CommandPalette] {
            assert!(info(cmd).enabled(typing));
            assert!(info(cmd).enabled(list));
        }
    }
}
