//! Window-owned resources, pane/tab state and shared accessors.

use super::Msg;
use crate::{
    palette::Palette,
    services::places::Places,
    session,
    settings::{FolderView, Settings, ViewMode},
    watch::FolderWatch,
};
use eframe::egui::{self, Rect};
use lucis_rover_core::{pane::Pane, path::display_path, tabs::TabSet};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};

pub(crate) const NOTICE_TIME: Duration = Duration::from_secs(6);

/// One tab: a folder view plus its change watcher.
pub(crate) struct Tab {
    /// Stable id so each tab keeps its own scroll position.
    pub id: u64,
    pub pane: Pane,
    pub watch: FolderWatch,
    /// Restored tabs load lazily the first time they're shown.
    pub(super) pending: Option<PathBuf>,
    pub(super) seen: Option<PathBuf>,
    pub view: ViewMode,
    /// The folder whose remembered view settings were last applied.
    pub(crate) view_for: Option<PathBuf>,
    /// The toolbar search box's query and state for this tab.
    pub search: crate::boxsearch::BoxSearch,
}

impl Tab {
    pub fn path(&self) -> Option<&Path> {
        self.pane.current().or(self.pending.as_deref())
    }

    pub fn title(&self) -> String {
        if let Some(label) = &self.search.label {
            return label.clone();
        }
        match self.path() {
            Some(p) if lucis_rover_core::path::is_this_pc(p) => "This PC".into(),
            Some(p) if lucis_rover_core::path::is_network(p) => "Network".into(),
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| display_path(p).trim_end_matches('\\').to_owned()),
            None => "New tab".into(),
        }
    }
}

/// One side of the window (left or right in dual-pane mode).
pub(crate) struct Side {
    pub tabs: TabSet<Tab>,
    /// `Some` while the address bar is in text-edit mode.
    pub address: Option<String>,
    pub focus_address: bool,
    pub focus_filter: bool,
    pub filter_had_focus: bool,
    pub rect: Rect,
    /// The inline rename (or new-folder name) field, if open.
    pub rename: Option<crate::jobs::Rename>,
    /// Columns in the current icon grid, for Up/Down navigation.
    pub grid_cols: usize,
    /// Where the keyboard cursor's row was last drawn (anchors keyboard-opened menus).
    pub cursor_rect: Option<Rect>,
    /// Last scroll offset and viewport height of the file list.
    pub scroll: (f32, f32),
}

pub struct App {
    pub(crate) ctx: egui::Context,
    pub(crate) sides: [Side; 2],
    pub(crate) split: bool,
    /// Left pane's share of the width in dual-pane mode.
    pub(crate) split_ratio: f32,
    pub(crate) active: usize,
    pub(crate) places: Places,
    pub(crate) tree: crate::navtree::NavTree,
    pub(crate) column_cache: crate::services::column_listings::ColumnCache,
    pub(crate) bookmarks: crate::bookmarks::Bookmarks,
    pub(crate) group_rename: Option<crate::sidebar::GroupRename>,
    /// Recording or confirming a shortcut on the Keyboard settings page.
    pub(crate) shortcut_edit: crate::settings_ui::ShortcutEdit,
    pub(super) saved_bookmarks: String,
    pub(crate) tags: crate::tags::Tags,
    pub(super) saved_tags: String,
    pub(crate) git: crate::git::Git,
    pub(crate) term: Option<crate::terminal::Term>,
    pub(crate) term_open: bool,
    /// The terminal had keyboard focus last frame (so app shortcuts stand aside).
    pub(crate) term_focused: bool,
    pub(crate) term_focus_request: bool,
    pub(crate) term_restart: bool,
    pub(crate) workspaces: crate::workspaces::Workspaces,
    pub(super) saved_workspaces: String,
    pub(crate) ws_dialog: Option<crate::workspaces::WsDialog>,
    pub(crate) tag_editor: Option<crate::tags_ui::TagEditor>,
    /// The open bookmark editor, and where the address-bar star was last drawn.
    pub(crate) bm_popup: Option<crate::bookmark_ui::BmPopup>,
    pub(crate) batch: Option<crate::rename_ui::BatchRename>,
    pub(crate) dups: Option<crate::dups_ui::DupFinder>,
    pub(crate) disk_usage: Option<crate::diskusage_ui::DiskUsage>,
    pub(crate) compare: Option<crate::compare_ui::Compare>,
    pub(crate) file_diff: Option<crate::diff_ui::FileDiff>,
    pub(crate) checksums: Option<crate::checksum_ui::Checksums>,
    pub(crate) pack: Option<crate::pack_ui::PackDialog>,
    pub(crate) basket: Vec<PathBuf>,
    pub(crate) folder_sizes: crate::foldersize::FolderSizes,
    pub(crate) search_folders: crate::searchfolders::SearchFolders,
    /// Where the sidebar basket was drawn, for drops from other apps.
    pub(crate) basket_rect: Option<egui::Rect>,
    pub(crate) props: crate::props_ui::Properties,
    /// First file picked for "Compare files", waiting for the second.
    pub(crate) diff_pick: Option<PathBuf>,
    pub(crate) star_rect: Rect,
    pub(crate) network_places: Vec<session::NetPlace>,
    pub(crate) network: crate::network_ui::NetworkState,
    pub(crate) cloud: crate::cloud_ui::CloudState,
    pub(crate) plugins: crate::plugins_ui::PluginState,
    pub(crate) components: crate::tools::Components,
    pub(crate) updater: crate::update::Updater,
    /// Start the current version again once this window has closed (after an update).
    pub(crate) restart_on_exit: bool,
    pub(crate) recent: Vec<PathBuf>,
    pub(crate) visits: Vec<session::Visit>,
    /// Items being dragged inside the window, and the drop target under the pointer this frame.
    pub(crate) drag: Option<crate::dragdrop::ItemDrag>,
    pub(crate) drop_hover: Option<PathBuf>,
    /// Files being dragged over the window from another app.
    pub(crate) external_drag: Option<Vec<PathBuf>>,
    /// A tab an item drag is resting on (tab id, since when), to open it after a moment.
    pub(crate) tab_spring: Option<(u64, Instant)>,
    pub(crate) settings: Settings,
    pub(super) applied: Option<Settings>,
    pub(super) theme_poll: Instant,
    /// Last applied backdrop: (material, dark frame, material active).
    pub(super) backdrop: Option<(crate::settings::Backdrop, bool, bool)>,
    pub(super) saved_settings: String,
    pub(crate) settings_open: bool,
    pub(crate) folder_views: Vec<(PathBuf, FolderView)>,
    pub(crate) notice: Option<(String, Instant)>,
    pub(crate) palette: Option<Palette>,
    pub(crate) path_completions: crate::services::path_completion::PathCompletions,
    pub(crate) fonts: crate::fonts::Fonts,
    pub(crate) tx: Sender<Msg>,
    pub(super) rx: Receiver<Msg>,
    pub(super) closed: Vec<PathBuf>,
    pub(super) next_tab_id: u64,
    pub(super) type_ahead: (String, Instant),
    pub(super) title: String,
    pub(super) snapshot: Option<crate::snapshot::Snapshot>,
    pub(super) saved_json: String,
    pub(super) last_save: Instant,
    pub(super) save_error_shown: bool,
    pub(crate) ops: crate::jobs::Ops,
    pub(crate) storage: crate::storage_ui::Storage,
    pub(crate) drive_health: Option<crate::health_ui::HealthView>,
    pub(crate) search: crate::search_ui::SearchState,
    pub(crate) index: crate::index_svc::IndexService,
    pub(crate) content: crate::content_svc::ContentService,
    /// Matching lines of `content:` results.
    pub(crate) snippets: crate::services::snippets::Snippets,
    pub(crate) preview: crate::preview_ui::PreviewState,
    pub(crate) archive: crate::archive_ui::ArchiveState,
    pub(crate) external_launches: crate::services::external_launch::Launches,
    pub(crate) tips: crate::tips::FolderTips,
    pub(crate) details: [crate::details::DetailsState; 2],
    pub(crate) icons: crate::icons::Icons,
    pub(crate) shell: crate::shellmenu::ShellHost,
    /// Set while running commands fired by the keyboard.
    pub(super) by_keyboard: bool,
}

impl App {
    // ---- accessors ------------------------------------------------------------

    pub(crate) fn pane(&self, side: usize) -> &Pane {
        &self.sides[side].tabs.active().pane
    }

    pub(crate) fn pane_mut(&mut self, side: usize) -> &mut Pane {
        &mut self.sides[side].tabs.active_mut().pane
    }

    /// The active tab's folder; `None` on This PC, Network and computer pages, which have no
    /// folder to act in.
    pub(crate) fn current(&self, side: usize) -> Option<PathBuf> {
        self.location(side)
            .filter(|p| !lucis_rover_core::path::is_page(p))
    }

    /// The active tab's address, including the This PC page.
    pub(crate) fn location(&self, side: usize) -> Option<PathBuf> {
        self.sides[side].tabs.active().path().map(Path::to_path_buf)
    }

    pub(super) fn visible_sides(&self) -> std::ops::Range<usize> {
        0..if self.split { 2 } else { 1 }
    }

    pub(crate) fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }
}
