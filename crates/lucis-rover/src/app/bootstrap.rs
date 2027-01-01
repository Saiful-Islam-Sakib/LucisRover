//! Application construction and compatible startup/session restoration.

use super::{
    App, Navigation, Side, Tab,
    state::{Features, Persistence, Preferences, Presentation, Services},
};
use crate::{
    services::stores::config::Configuration,
    session::Session,
    settings::{Settings, Startup, ViewMode},
    watch::FolderWatch,
};
use eframe::egui::{self, Rect};
use lucis_rover_core::{pane::Pane, tabs::TabSet};
use std::{path::PathBuf, time::Instant};

impl App {
    /// `open` is a folder from the command line; it's added as a tab on top of the restored session.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Option<PathBuf>,
        home: PathBuf,
        instance: Option<lucis_rover_platform::pipe::Server>,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        let mut startup_notices = Vec::new();
        let input = match crate::keyhook::install(cc, &ctx) {
            Ok(input) => Some(input),
            Err(error) => {
                startup_notices.push(error);
                None
            }
        };
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        let config_root = crate::platform::dirs::AppDirs::discover().config;
        // The administrator window keeps its own tabs, undo history and transfer queue: what it
        // did can't be undone or resumed from a normal window.
        let elevated = crate::services::instance::admin_window();
        let own = |normal: &'static str, admin: &'static str| if elevated { admin } else { normal };
        let (session_store, mut saved) = Configuration::load(
            config_root.as_deref(),
            own("session.json", "session-admin.json"),
            8 * 1024 * 1024,
            Session::default(),
            Session::normalized,
        );
        let (settings_store, settings) = Configuration::load(
            config_root.as_deref(),
            "settings.json",
            4 * 1024 * 1024,
            Settings {
                show_hidden: saved.show_hidden,
                ..Settings::default()
            },
            Settings::normalized,
        );
        if !settings.restore_tabs {
            saved.sides.clear();
            saved.split = false;
            saved.windows.clear();
        }
        let placeholder = |ctx: &egui::Context| {
            Side::new(Tab {
                id: 0,
                pane: Pane::new({
                    let c = ctx.clone();
                    move || c.request_repaint()
                }),
                watch: FolderWatch::new(),
                pending: None,
                seen: None,
                view: ViewMode::Details,
                view_for: None,
                search: Default::default(),
                archive: None,
            })
        };
        crate::ui::widgets::restore_placements(&ctx, saved.tool_windows.clone());
        let navigation = Navigation::from_session([placeholder(&ctx), placeholder(&ctx)], &saved);
        let tree = crate::navtree::NavTree::new();
        let (bookmarks_store, bookmarks) = Configuration::load(
            config_root.as_deref(),
            "bookmarks.json",
            8 * 1024 * 1024,
            crate::bookmarks::Bookmarks::migrate(&saved.favorites),
            crate::bookmarks::Bookmarks::normalized,
        );
        let bookmarks_store = bookmarks_store.merging_items(crate::bookmarks::Bookmarks::ITEMS);
        let (tags_store, tags) = Configuration::load(
            config_root.as_deref(),
            "tags.json",
            16 * 1024 * 1024,
            crate::tags::Tags::default(),
            crate::tags::Tags::normalized,
        );
        let tags_store = tags_store.merging_items(crate::tags::Tags::ITEMS);
        let (workspaces_store, workspaces) = Configuration::load(
            config_root.as_deref(),
            "workspaces.json",
            16 * 1024 * 1024,
            crate::workspaces::Workspaces::default(),
            crate::workspaces::Workspaces::normalized,
        );
        let workspaces_store = workspaces_store.merging_items(crate::workspaces::Workspaces::ITEMS);
        let (search_folders_store, list) = Configuration::load(
            config_root.as_deref(),
            "search-folders.json",
            8 * 1024 * 1024,
            Vec::new(),
            Ok,
        );
        let search_folders_store =
            search_folders_store.merging_items(crate::features::search_folders::state::ITEMS);
        let search_folders = crate::searchfolders::SearchFolders {
            list,
            ..Default::default()
        };
        let (saved_searches_store, saved_searches) = Configuration::load(
            config_root.as_deref(),
            "saved-searches.json",
            8 * 1024 * 1024,
            Vec::new(),
            Ok,
        );
        let saved_searches_store =
            saved_searches_store.merging_items(crate::features::search::state::SAVED_ITEMS);
        let cloud = crate::cloud_ui::CloudState::new(&crate::ui::repaint::wake(&ctx));
        let components = crate::tools::Components::new(&crate::ui::repaint::wake(&ctx));
        let updater = crate::update::Updater::new(&crate::ui::repaint::wake(&ctx));
        let theme_poll = Instant::now();
        let fonts = crate::fonts::Fonts::install(&ctx);
        let shell = crate::shellmenu::ShellHost::start(&crate::ui::repaint::wake(&ctx));
        let snapshot = crate::snapshot::Snapshot::from_env(cc);
        let last_save = Instant::now();
        let (journal_store, journal) = Configuration::load(
            config_root.as_deref(),
            own(
                crate::features::jobs::state::JOURNAL_FILE,
                "journal-admin.json",
            ),
            64 * 1024 * 1024,
            lucis_rover_ops::journal::Journal::default(),
            lucis_rover_ops::journal::Journal::validated,
        );
        let (queue_store, saved_transfers) = Configuration::load(
            config_root.as_deref(),
            own(crate::features::jobs::state::QUEUE_FILE, "queue-admin.json"),
            64 * 1024 * 1024,
            Vec::new(),
            Ok,
        );
        let mut ops = crate::jobs::Ops::from_saved(journal, saved_transfers);
        ops.observe_persistence(journal_store.error(), queue_store.error());
        let (mounts_store, saved_mounts) = Configuration::load(
            config_root.as_deref(),
            "linux-mounts.json",
            8 * 1024 * 1024,
            Vec::new(),
            Ok,
        );
        let mounts_store = mounts_store.merging_items(crate::features::storage::state::MOUNT_ITEMS);
        let mut storage = crate::storage_ui::Storage::from_saved(saved_mounts);
        storage.observe_persistence(mounts_store.error(), !mounts_store.pending());
        let mut app = Self {
            navigation,
            services: Services {
                places: Default::default(),
                tree,
                column_cache: Default::default(),
                column_facts: Default::default(),
                git: Default::default(),
                folder_sizes: Default::default(),
                components,
                updater,
                path_completions: Default::default(),
                index: Default::default(),
                content: Default::default(),
                snippets: Default::default(),
                external_launches: Default::default(),
                tips: Default::default(),
                details: Default::default(),
                icons: Default::default(),
                shell,
                log_maintenance: None,
                instance: None,
            },
            features: Features {
                bookmarks,
                tags,
                terms: Default::default(),
                term_open: false,
                term_focused: false,
                term_focus_request: false,
                workspaces,
                batch: None,
                dups: None,
                disk_usage: None,
                compare: None,
                file_diff: None,
                checksums: None,
                recycle_bin: Default::default(),
                activity: Default::default(),
                pack: None,
                basket: saved.basket.clone(),
                basket_probe: Default::default(),
                search_folders,
                props: Default::default(),
                network_places: saved.network_places.clone(),
                network: Default::default(),
                cloud,
                plugins: Default::default(),
                ops,
                storage,
                drive_health: Default::default(),
                search: crate::search_ui::SearchState::default(),
                preview: crate::preview_ui::PreviewState::default(),
                archive: crate::archive_ui::ArchiveState::default(),
            },
            preferences: Preferences {
                settings,
                applied: None,
                theme_poll,
                backdrop: None,
            },
            presentation: Presentation {
                input,
                group_rename: None,
                shortcut_edit: Default::default(),
                ws_dialog: None,
                tag_editor: None,
                bm_popup: None,
                basket_rect: None,
                diff_pick: None,
                star_rect: Rect::NOTHING,
                settings_open: false,
                settings_about: false,
                folder_sizes_at: None,
                notice: None,
                notice_window: None,
                palette: None,
                fonts,
                title: String::new(),
                by_keyboard: false,
            },
            persistence: Persistence {
                bookmarks: bookmarks_store,
                tags: tags_store,
                workspaces: workspaces_store,
                settings: settings_store,
                search_folders: search_folders_store,
                saved_searches: saved_searches_store,
                session: session_store,
                journal: journal_store,
                queue: queue_store,
                linux_mounts: mounts_store,
                last_save,
                requested: false,
            },
            restart_on_exit: false,
            windows: Default::default(),
            snapshot,
            ctx,
        };
        app.features.search.saved = saved_searches;
        app.component_action(crate::tools::Action::Detect);
        if !app.preferences.settings.long_paths_offered
            && let Err(error) = app.services.components.refresh_long_paths()
        {
            startup_notices.push(error);
        }
        if !startup_notices.is_empty() {
            app.notify(startup_notices.join("\n"));
        }
        app.apply_settings(&app.ctx.clone());
        let fresh = saved.sides.is_empty();
        let home = match app.preferences.settings.startup {
            Startup::LastFolder => app.navigation.recent.first().cloned().unwrap_or(home),
            Startup::Home => home,
            Startup::ThisPc => lucis_rover_core::path::this_pc(),
        };
        for i in 0..2 {
            let state = saved.sides.get(i).cloned().unwrap_or_default();
            let tabs = app.restored_tabs(state).unwrap_or_else(|| {
                let first = match (&open, fresh && i == 0) {
                    (Some(p), true) => p.clone(),
                    _ => home.clone(),
                };
                TabSet::new(app.make_tab(first, true))
            });
            app.navigation.sides[i].tabs = tabs;
        }
        if let Some(p) = saved
            .place
            .filter(|p| crate::ui::widgets::on_screen(&app.ctx, *p))
        {
            app.ctx
                .send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(p[0], p[1])));
            app.ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(p[2], p[3])));
        }
        if saved.maximized {
            app.ctx
                .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        app.restore_windows(&saved.windows, &home);
        // A folder from the command line goes to the active side, reusing a tab already showing it.
        if let Some(p) = open
            && !fresh
        {
            let s = app.navigation.active;
            let existing = app.navigation.sides[s]
                .tabs
                .iter()
                .position(|t| t.path() == Some(p.as_path()));
            match existing {
                Some(i) => {
                    app.navigation.sides[s].tabs.activate(i);
                }
                None => app.open_tab(s, p, true),
            }
        }
        app.start_instance_listener(instance);
        app.load_places();
        app.start_update_check();
        app.cloud_start();
        app.plugins_scan();
        app.load_storage();
        app
    }
}

impl App {
    /// The tabs a session saved for one side, or `None` if it saved none.
    pub(super) fn restored_tabs(
        &mut self,
        state: crate::session::SideState,
    ) -> Option<TabSet<Tab>> {
        let tabs: Vec<Tab> = state
            .tabs
            .into_iter()
            .enumerate()
            .map(|(k, p)| {
                let query = state.searches.get(k).filter(|q| !q.is_empty());
                let label = query.and_then(|q| self.features.search_folders.name_of(&p, q));
                let mut tab = self.restored_tab(p, state.archives.get(k).and_then(Option::as_ref));
                if tab.archive.is_none()
                    && let (Some(q), Some(label)) = (query, label)
                {
                    tab.search.text = q.clone();
                    tab.search.label = Some(label);
                    tab.search.now();
                }
                tab
            })
            .collect();
        TabSet::from_vec(tabs, state.active)
    }
}
