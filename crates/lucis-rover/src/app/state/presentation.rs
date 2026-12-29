//! Window-lifetime presentation, editor drafts and input geometry.

use crate::palette::Palette;
use eframe::egui::Rect;
use std::{path::PathBuf, time::Instant};

pub(crate) struct Presentation {
    pub(in crate::app) input: Option<lucis_rover_platform::window_input::WindowInput>,
    pub(crate) group_rename: Option<crate::sidebar::GroupRename>,
    /// Recording or confirming a shortcut on the Keyboard settings page.
    pub(crate) shortcut_edit: crate::settings_ui::ShortcutEdit,
    pub(crate) ws_dialog: Option<crate::workspaces::WsDialog>,
    pub(crate) tag_editor: Option<crate::tags_ui::TagEditor>,
    /// The open bookmark editor, and where the address-bar star was last drawn.
    pub(crate) bm_popup: Option<crate::bookmark_ui::BmPopup>,
    /// Where the sidebar basket was drawn, for drops from other apps.
    pub(crate) basket_rect: Option<Rect>,
    /// First file picked for "Compare files", waiting for the second.
    pub(crate) diff_pick: Option<PathBuf>,
    pub(crate) star_rect: Rect,
    pub(crate) settings_open: bool,
    pub(crate) settings_about: bool,
    /// Last pane scheduling pass; the folder-size cache and worker are service-owned.
    pub(in crate::app) folder_sizes_at: Option<Instant>,
    pub(crate) notice: Option<(String, Instant)>,
    /// The window whose action or work raised the notice (`None`: the window used last).
    pub(crate) notice_window: Option<crate::ui::routing::Window>,
    pub(crate) palette: Option<Palette>,
    pub(crate) fonts: crate::fonts::Fonts,
    pub(in crate::app) title: String,
    /// Set while running commands fired by the keyboard.
    pub(in crate::app) by_keyboard: bool,
}
