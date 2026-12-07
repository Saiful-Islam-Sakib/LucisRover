//! Typed worker replies and frame-time result routing.

use super::App;
use crate::sidebar::Places;
use eframe::egui;
use std::path::PathBuf;

pub(crate) enum Msg {
    Places(Places),
    Notice(String),
    Completion(String, crate::palette::Completion),
    Job(u64, crate::jobs::JobEvent),
    Storage(Box<lucis_rover_storage::Snapshot>),
    Ejected(char, Result<(), String>),
    StorageOperation(Result<String, String>),
    /// Disk number, the report, and whether it came from the elevated helper.
    DriveHealth(
        u32,
        Result<lucis_rover_storage::smart::SmartReport, String>,
        bool,
    ),
    WslDistros(Result<Vec<String>, String>),
    LinuxMounted(
        lucis_rover_storage::Disk,
        lucis_rover_storage::Partition,
        String,
        Result<(PathBuf, bool), String>,
    ),
    LinuxUnmounted(
        lucis_rover_storage::Disk,
        lucis_rover_storage::Partition,
        String,
        Result<String, String>,
    ),
    SearchCompleted(Box<crate::search::SearchReport>),
    /// Search-box results for a tab: (tab id, generation, results).
    BoxSearch(u64, u64, Box<Result<crate::boxsearch::Found, String>>),
    PreviewCompleted(u64, Result<crate::preview::PreviewData, String>),
    ArchiveLoaded(u64, Result<std::sync::Arc<crate::archive::Catalog>, String>),
    FolderTip(PathBuf, String),
    DetailsLoaded(PathBuf, Result<crate::preview::PreviewData, String>),
    Icon(crate::icons::Key, Option<egui::ColorImage>),
    Shell(crate::shellmenu::Reply),
    Network(crate::network_ui::NetMsg),
    TreeChildren(PathBuf, Vec<PathBuf>),
    /// `git status` finished for a work tree.
    Git(
        PathBuf,
        Result<crate::git::Repo, String>,
        std::time::Duration,
    ),
    /// A column view listing finished loading.
    ColumnList(PathBuf, Vec<lucis_rover_core::entry::Entry>),
    /// A plugin action finished.
    PluginDone(Box<crate::plugins_ui::PluginDone>),
}

impl App {
    // ---- per-frame work ---------------------------------------------------------

    pub(super) fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Places(p) => self.places = Some(p),
                Msg::TreeChildren(p, c) => self.tree.set_children(p, c),
                Msg::ColumnList(p, v) => self.column_cache.set(p, v),
                Msg::Notice(n) => self.notify(n),
                Msg::PluginDone(d) => self.plugin_done(*d),
                Msg::Shell(reply) => match reply {
                    crate::shellmenu::Reply::Run(cmd) => self.run(cmd),
                    crate::shellmenu::Reply::OpenFolder(p) => self.open_folder(self.active, p),
                    crate::shellmenu::Reply::Notice(n) => self.notify(n),
                },
                Msg::Completion(q, c) => {
                    if let Some(p) = &mut self.palette {
                        p.set_completion(&q, c);
                    }
                }
                Msg::Job(id, ev) => self.job_event(id, ev),
                Msg::Storage(s) => self.storage_loaded(*s),
                Msg::Ejected(letter, result) => self.ejected(letter, result),
                Msg::StorageOperation(result) => match result {
                    Ok(message) => {
                        self.notify(message);
                        self.rescan_devices();
                    }
                    Err(error) => self.notify(error),
                },
                Msg::DriveHealth(disk, result, admin) => {
                    self.drive_health_loaded(disk, result, admin)
                }
                Msg::WslDistros(result) => self.wsl_distros_loaded(result),
                Msg::LinuxMounted(disk, partition, distro, result) => {
                    self.linux_mounted(disk, partition, distro, result)
                }
                Msg::LinuxUnmounted(disk, partition, distro, result) => {
                    self.linux_unmounted(disk, partition, distro, result)
                }
                Msg::SearchCompleted(report) => self.search_completed(*report),
                Msg::BoxSearch(tab, generation, r) => self.box_search_done(tab, generation, *r),
                Msg::PreviewCompleted(id, result) => self.preview_completed(id, result),
                Msg::ArchiveLoaded(id, result) => self.archive_loaded(id, result),
                Msg::FolderTip(path, tip) => self.folder_tip_ready(path, tip),
                Msg::DetailsLoaded(path, result) => self.details_loaded(path, result),
                Msg::Icon(key, image) => self.icons.loaded(&self.ctx, key, image),
                Msg::Network(m) => self.network_msg(m),
                Msg::Git(root, r, took) => self.git.finished(root, r, took),
            }
        }
    }
}
