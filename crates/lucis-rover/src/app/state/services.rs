//! Window-lifetime shared reads, native dispatch and external component services.

pub(crate) struct Services {
    pub(crate) places: crate::services::places::Places,
    pub(crate) tree: crate::navtree::NavTree,
    pub(crate) column_cache: crate::services::column_listings::ColumnCache,
    pub(crate) column_facts: crate::services::column_facts::ColumnFacts,
    pub(crate) git: crate::git::Git,
    pub(crate) folder_sizes: crate::foldersize::FolderSizes,
    pub(crate) components: crate::tools::Components,
    pub(crate) updater: crate::update::Updater,
    pub(crate) path_completions: crate::services::path_completion::PathCompletions,
    pub(crate) index: crate::index_svc::IndexService,
    pub(crate) content: crate::content_svc::ContentService,
    /// Matching lines of `content:` results.
    pub(crate) snippets: crate::services::snippets::Snippets,
    pub(crate) external_launches: crate::services::external_launch::Launches,
    pub(crate) tips: crate::tips::FolderTips,
    pub(crate) details: [crate::details::DetailsState; 2],
    pub(crate) icons: crate::icons::Icons,
    pub(crate) shell: crate::shellmenu::ShellHost,
    /// Archiving and pruning log files, started when logging settings apply.
    pub(crate) log_maintenance: Option<crate::services::tasks::Task<Vec<String>>>,
    /// Serves later launches (Settings › Startup › Opening Lucis Rover again).
    pub(crate) instance: Option<crate::app::instance::Listener>,
}
