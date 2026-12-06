//! Every user action, its label, and its default shortcuts. The keymap, menus and command palette
//! all read from [`COMMANDS`], so a shortcut shown in the UI is always the one that works.

use egui::{Key, KeyboardShortcut, Modifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Back,
    Forward,
    Up,
    Refresh,
    EditAddress,
    Filter,
    ToggleHidden,
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    OpenInNewTab,
    ToggleSplit,
    SwitchSide,
    ShowInOtherSide,
    SwapSides,
    ToggleFavorite,
    Terminal,
    CommandPalette,
    GoTo,
    OpenStorage,
    FindDuplicates,
    DiskUsage,
    CompareFolders,
    CompareFiles,
    Checksums,
    AddToBasket,
    BasketCopyHere,
    BasketMoveHere,
    ClearBasket,
    SaveSearch,
    ComparePanes,
    SaveWorkspace,
    ToggleTerminal,
    CloseWorkspace,
    Search,
    QuickLook,
    OpenWith,
    BrowseArchive,
    CompressZip,
    CompressAs,
    ExtractAll,
    EjectCurrent,
    MountImage,
    CopyPath,
    CopyName,
    Reveal,
    RescanDrives,
    CopyItems,
    CutItems,
    Paste,
    Trash,
    DeletePermanently,
    Rename,
    BatchRename,
    NewFolder,
    Undo,
    Redo,
    Duplicate,
    CreateSymlink,
    CreateHardLink,
    CreateJunction,
    PasteSymlink,
    PasteHardLink,
    PasteJunction,
    CopyToOther,
    MoveToOther,
    OpenSettings,
    RunAsAdmin,
    ViewDetails,
    ViewSmallIcons,
    ViewMediumIcons,
    ViewLargeIcons,
    ViewColumns,
    ToggleDetailsPane,
    SelectAll,
    Properties,
    FolderProperties,
    WindowsProperties,
    ShellMenu,
    FolderShellMenu,
    GoNetwork,
    MapNetworkDrive,
    DisconnectNetworkDrive,
    AddNetworkLocation,
    AddCloudConnection,
}

pub struct CmdInfo {
    pub cmd: Cmd,
    pub label: &'static str,
    pub keys: &'static [KeyboardShortcut],
    /// Fires even while a text field has focus.
    pub global: bool,
}

const fn k(m: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, key)
}

const NONE: Modifiers = Modifiers::NONE;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT: Modifiers = Modifiers::SHIFT;
const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

const fn c(
    cmd: Cmd,
    label: &'static str,
    keys: &'static [KeyboardShortcut],
    global: bool,
) -> CmdInfo {
    CmdInfo {
        cmd,
        label,
        keys,
        global,
    }
}

/// egui ignores extra Shift/Alt when matching, so shortcuts with more modifiers come first.
pub const COMMANDS: &[CmdInfo] = &[
    c(
        Cmd::CommandPalette,
        "Command palette",
        &[k(CTRL_SHIFT, Key::P)],
        true,
    ),
    c(
        Cmd::ReopenTab,
        "Reopen closed tab",
        &[k(CTRL_SHIFT, Key::T)],
        true,
    ),
    c(
        Cmd::PrevTab,
        "Previous tab",
        &[k(CTRL_SHIFT, Key::Tab), k(CTRL, Key::PageUp)],
        true,
    ),
    c(
        Cmd::CopyPath,
        "Copy path of selected items",
        &[k(CTRL_SHIFT, Key::C)],
        false,
    ),
    c(
        Cmd::Terminal,
        "Open terminal here",
        &[k(CTRL_SHIFT, Key::Backtick)],
        true,
    ),
    c(
        Cmd::SwapSides,
        "Swap left and right panes",
        &[k(CTRL_SHIFT, Key::U)],
        true,
    ),
    c(
        Cmd::ShowInOtherSide,
        "Show this folder in the other pane",
        &[k(CTRL_SHIFT, Key::O)],
        true,
    ),
    c(
        Cmd::ViewLargeIcons,
        "View: Large icons",
        &[k(CTRL_SHIFT, Key::Num2)],
        true,
    ),
    c(
        Cmd::ViewMediumIcons,
        "View: Medium icons",
        &[k(CTRL_SHIFT, Key::Num3)],
        true,
    ),
    c(
        Cmd::ViewSmallIcons,
        "View: Small icons",
        &[k(CTRL_SHIFT, Key::Num4)],
        true,
    ),
    c(
        Cmd::ViewColumns,
        "View: Columns",
        &[k(CTRL_SHIFT, Key::Num5)],
        true,
    ),
    c(
        Cmd::ViewDetails,
        "View: Details",
        &[k(CTRL_SHIFT, Key::Num6)],
        true,
    ),
    c(
        Cmd::ToggleDetailsPane,
        "Show or hide the details pane",
        &[k(ALT.plus(SHIFT), Key::P)],
        true,
    ),
    c(
        Cmd::Back,
        "Back",
        &[k(ALT, Key::ArrowLeft), k(NONE, Key::BrowserBack)],
        true,
    ),
    c(
        Cmd::Forward,
        "Forward",
        &[k(ALT, Key::ArrowRight), k(NONE, Key::BrowserForward)],
        true,
    ),
    c(
        Cmd::Up,
        "Up to parent folder",
        &[k(ALT, Key::ArrowUp)],
        true,
    ),
    c(
        Cmd::EditAddress,
        "Edit address",
        &[k(CTRL, Key::L), k(ALT, Key::D)],
        true,
    ),
    c(
        Cmd::Refresh,
        "Refresh",
        &[k(NONE, Key::F5), k(CTRL, Key::R)],
        true,
    ),
    c(
        Cmd::Search,
        "Search inside files…",
        &[k(CTRL_SHIFT, Key::F)],
        true,
    ),
    c(
        Cmd::Filter,
        "Search this folder and subfolders",
        &[k(CTRL, Key::F), k(NONE, Key::F3)],
        true,
    ),
    c(
        Cmd::ToggleHidden,
        "Show or hide hidden files",
        &[k(CTRL, Key::H)],
        true,
    ),
    c(Cmd::NewTab, "New tab", &[k(CTRL, Key::T)], true),
    c(Cmd::CloseTab, "Close tab", &[k(CTRL, Key::W)], true),
    c(
        Cmd::NextTab,
        "Next tab",
        &[k(CTRL, Key::Tab), k(CTRL, Key::PageDown)],
        true,
    ),
    c(
        Cmd::OpenInNewTab,
        "Open selected folder in a new tab",
        &[k(CTRL, Key::Enter)],
        false,
    ),
    c(
        Cmd::ToggleSplit,
        "Toggle dual pane",
        &[k(CTRL, Key::Backslash), k(NONE, Key::F3)],
        true,
    ),
    c(
        Cmd::SwitchSide,
        "Switch to the other pane",
        &[k(NONE, Key::F6)],
        true,
    ),
    c(
        Cmd::ToggleFavorite,
        "Bookmark this location",
        &[k(CTRL, Key::D)],
        true,
    ),
    c(Cmd::GoTo, "Go to folder…", &[k(CTRL, Key::P)], true),
    c(Cmd::OpenStorage, "Open storage dashboard", &[], true),
    c(Cmd::FindDuplicates, "Find duplicate files…", &[], true),
    c(Cmd::DiskUsage, "Disk usage (treemap)…", &[], true),
    c(Cmd::CompareFolders, "Compare folders…", &[], true),
    c(Cmd::CompareFiles, "Compare files…", &[], false),
    c(Cmd::Checksums, "Checksums…", &[], false),
    c(Cmd::AddToBasket, "Add to basket", &[k(CTRL, Key::B)], false),
    c(Cmd::BasketCopyHere, "Copy basket items here", &[], true),
    c(Cmd::BasketMoveHere, "Move basket items here", &[], true),
    c(Cmd::ClearBasket, "Clear basket", &[], true),
    c(Cmd::SaveSearch, "Save search as virtual folder…", &[], true),
    c(Cmd::ComparePanes, "Compare split panes", &[], true),
    c(Cmd::SaveWorkspace, "Save tabs as workspace…", &[], true),
    c(
        Cmd::ToggleTerminal,
        "Toggle terminal panel",
        &[k(CTRL, Key::Backtick)],
        true,
    ),
    c(Cmd::CloseWorkspace, "Close workspace", &[], true),
    c(
        Cmd::QuickLook,
        "Quick Look preview",
        &[k(NONE, Key::Space)],
        false,
    ),
    c(Cmd::OpenWith, "Open selected file with…", &[], false),
    c(Cmd::BrowseArchive, "Browse archive", &[], false),
    c(Cmd::CompressZip, "Compress to ZIP file", &[], false),
    c(Cmd::CompressAs, "Compress to… (7z, tar, …)", &[], false),
    c(Cmd::ExtractAll, "Extract all", &[], false),
    c(Cmd::EjectCurrent, "Safely eject current drive", &[], true),
    c(Cmd::MountImage, "Mount selected ISO/VHD/VHDX", &[], false),
    c(
        Cmd::NewFolder,
        "New folder",
        &[k(CTRL_SHIFT, Key::N)],
        false,
    ),
    c(
        Cmd::DeletePermanently,
        "Delete permanently",
        &[k(SHIFT, Key::Delete)],
        false,
    ),
    c(
        Cmd::Trash,
        "Move to Recycle Bin",
        &[k(NONE, Key::Delete)],
        false,
    ),
    c(
        Cmd::BatchRename,
        "Batch rename…",
        &[k(CTRL_SHIFT, Key::F2)],
        false,
    ),
    c(Cmd::Rename, "Rename", &[k(NONE, Key::F2)], false),
    c(Cmd::CopyItems, "Copy", &[k(CTRL, Key::C)], false),
    c(Cmd::CutItems, "Cut", &[k(CTRL, Key::X)], false),
    c(Cmd::Paste, "Paste", &[k(CTRL, Key::V)], false),
    // Before Undo: Ctrl+Z also matches Ctrl+Shift+Z.
    c(
        Cmd::Redo,
        "Redo last undone file operation",
        &[k(CTRL, Key::Y), k(CTRL_SHIFT, Key::Z)],
        false,
    ),
    c(
        Cmd::Undo,
        "Undo last file operation",
        &[k(CTRL, Key::Z)],
        false,
    ),
    c(Cmd::Duplicate, "Duplicate", &[], false),
    c(
        Cmd::CreateSymlink,
        "Create symbolic link to selected items",
        &[],
        false,
    ),
    c(
        Cmd::CreateHardLink,
        "Create hard link to selected files",
        &[],
        false,
    ),
    c(
        Cmd::CreateJunction,
        "Create junction to selected folders",
        &[],
        false,
    ),
    c(Cmd::PasteSymlink, "Paste as symbolic link", &[], false),
    c(Cmd::PasteHardLink, "Paste as hard link", &[], false),
    c(Cmd::PasteJunction, "Paste as junction", &[], false),
    c(Cmd::CopyToOther, "Copy to the other pane", &[], false),
    c(Cmd::MoveToOther, "Move to the other pane", &[], false),
    c(Cmd::CopyName, "Copy name of selected items", &[], false),
    c(Cmd::Reveal, "Show in Windows Explorer", &[], false),
    c(Cmd::RescanDrives, "Rescan drives", &[], false),
    c(Cmd::OpenSettings, "Settings", &[k(CTRL, Key::Comma)], true),
    c(
        Cmd::RunAsAdmin,
        "Open a new window as administrator",
        &[],
        true,
    ),
    c(Cmd::SelectAll, "Select all", &[], false),
    c(
        Cmd::Properties,
        "Properties of selected items",
        &[k(ALT, Key::Enter)],
        false,
    ),
    c(
        Cmd::FolderProperties,
        "Properties of this folder",
        &[],
        false,
    ),
    c(
        Cmd::WindowsProperties,
        "Windows Properties (Explorer's dialog)",
        &[],
        false,
    ),
    c(
        Cmd::ShellMenu,
        "Show more options (Windows menu)",
        &[k(SHIFT, Key::F10)],
        false,
    ),
    c(
        Cmd::FolderShellMenu,
        "Windows menu for this folder",
        &[],
        false,
    ),
    c(Cmd::GoNetwork, "Go to Network", &[], true),
    c(Cmd::MapNetworkDrive, "Map network drive…", &[], true),
    c(
        Cmd::DisconnectNetworkDrive,
        "Disconnect network drive…",
        &[],
        true,
    ),
    c(Cmd::AddNetworkLocation, "Add network location…", &[], true),
    c(Cmd::AddCloudConnection, "Add cloud connection…", &[], true),
];

pub fn info(cmd: Cmd) -> &'static CmdInfo {
    COMMANDS
        .iter()
        .find(|i| i.cmd == cmd)
        .expect("every command is listed")
}

/// Human-readable first shortcut, e.g. "Ctrl+Shift+P".
pub fn shortcut_text(ctx: &egui::Context, cmd: Cmd) -> String {
    info(cmd)
        .keys
        .first()
        .map(|s| ctx.format_shortcut(s))
        .unwrap_or_default()
}
