//! Persistent feature ownership; hiding a view does not replace its accepted work.

use crate::session;
use std::path::PathBuf;

pub(crate) struct Features {
    pub(crate) bookmarks: crate::bookmarks::Bookmarks,
    pub(crate) tags: crate::tags::Tags,
    pub(crate) terms: crate::terminal::Terms,
    pub(crate) term_open: bool,
    /// The terminal had keyboard focus last frame (so app shortcuts stand aside).
    pub(crate) term_focused: bool,
    pub(crate) term_focus_request: bool,
    pub(crate) workspaces: crate::workspaces::Workspaces,
    pub(crate) batch: Option<crate::rename_ui::BatchRename>,
    pub(crate) dups: Option<crate::dups_ui::DupFinder>,
    pub(crate) disk_usage: Option<crate::diskusage_ui::DiskUsage>,
    pub(crate) compare: Option<crate::compare_ui::Compare>,
    pub(crate) file_diff: Option<crate::diff_ui::FileDiff>,
    pub(crate) checksums: Option<crate::checksum_ui::Checksums>,
    pub(crate) recycle_bin: crate::features::recycle_bin::state::RecycleBin,
    pub(crate) activity: crate::features::activity::state::Activity,
    pub(crate) pack: Option<crate::pack_ui::PackDialog>,
    pub(crate) basket: Vec<PathBuf>,
    pub(crate) basket_probe: crate::features::basket::state::Probe,
    pub(crate) search_folders: crate::searchfolders::SearchFolders,
    pub(crate) props: crate::props_ui::Properties,
    pub(crate) network_places: Vec<session::NetPlace>,
    pub(crate) network: crate::network_ui::NetworkState,
    pub(crate) cloud: crate::cloud_ui::CloudState,
    pub(crate) plugins: crate::plugins_ui::PluginState,
    pub(crate) ops: crate::jobs::Ops,
    pub(crate) storage: crate::storage_ui::Storage,
    pub(crate) drive_health: crate::health_ui::Health,
    pub(crate) search: crate::search_ui::SearchState,
    pub(crate) preview: crate::preview_ui::PreviewState,
    pub(crate) archive: crate::archive_ui::ArchiveState,
}
