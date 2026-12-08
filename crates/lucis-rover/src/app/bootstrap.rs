//! Application construction and compatible startup/session restoration.

use super::{App, Side, Tab};
use crate::{
    session::Session,
    settings::{Settings, Startup, ViewMode},
    watch::FolderWatch,
};
use eframe::egui::{self, Rect};
use lucis_rover_core::{pane::Pane, tabs::TabSet};
use std::{path::PathBuf, time::Instant};

impl App {
    /// `open` is a folder from the command line; it's added as a tab on top of the restored session.
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>, home: PathBuf) -> Self {
        let ctx = cc.egui_ctx.clone();
        crate::keyhook::install(cc, &ctx);
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        let mut saved = Session::load();
        let settings = Settings::load(&saved);
        if !settings.restore_tabs {
            saved.sides.clear();
            saved.split = false;
        }
        let placeholder = |ctx: &egui::Context| Side {
            tabs: TabSet::new(Tab {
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
            }),
            address: None,
            focus_address: false,
            focus_filter: false,
            filter_had_focus: false,
            rect: Rect::NOTHING,
            rename: None,
            grid_cols: 1,
            cursor_rect: None,
            scroll: (0.0, 0.0),
        };
        let mut app = Self {
            sides: [placeholder(&ctx), placeholder(&ctx)],
            split: saved.split,
            split_ratio: if (0.1..=0.9).contains(&saved.split_ratio) {
                saved.split_ratio
            } else {
                0.5
            },
            active: if saved.split {
                saved.active_side.min(1)
            } else {
                0
            },
            places: Default::default(),
            tree: crate::navtree::NavTree::new(),
            column_cache: Default::default(),
            backdrop: None,
            bookmarks: crate::bookmarks::Bookmarks::load(&saved.favorites),
            group_rename: None,
            shortcut_edit: Default::default(),
            saved_bookmarks: String::new(),
            tags: crate::tags::Tags::load(),
            saved_tags: String::new(),
            git: Default::default(),
            term: None,
            term_open: false,
            term_focused: false,
            term_focus_request: false,
            term_restart: false,
            workspaces: crate::workspaces::Workspaces::load(),
            saved_workspaces: String::new(),
            ws_dialog: None,
            tag_editor: None,
            bm_popup: None,
            batch: None,
            dups: None,
            disk_usage: None,
            file_diff: None,
            checksums: None,
            pack: None,
            basket: saved.basket.clone(),
            basket_rect: None,
            folder_sizes: Default::default(),
            search_folders: crate::searchfolders::SearchFolders::load(),
            props: Default::default(),
            diff_pick: None,
            compare: None,
            star_rect: Rect::NOTHING,
            network_places: saved.network_places.clone(),
            network: Default::default(),
            cloud: crate::cloud_ui::CloudState::new(&crate::ui::repaint::wake(&ctx)),
            plugins: Default::default(),
            components: {
                let ctx = ctx.clone();
                crate::tools::Components::new(move || ctx.request_repaint())
            },
            updater: {
                let ctx = ctx.clone();
                crate::update::Updater::new(move || ctx.request_repaint())
            },
            restart_on_exit: false,
            recent: saved.recent.clone(),
            visits: saved.visits.clone(),
            drag: None,
            drop_hover: None,
            external_drag: None,
            tab_spring: None,
            saved_settings: settings.to_json(),
            settings,
            applied: None,
            theme_poll: Instant::now(),
            settings_open: false,
            folder_views: saved.folder_views.clone(),
            notice: None,
            palette: None,
            path_completions: Default::default(),
            fonts: crate::fonts::Fonts::install(&ctx),
            shell: crate::shellmenu::ShellHost::start(&crate::ui::repaint::wake(&ctx)),
            by_keyboard: false,
            closed: Vec::new(),
            next_tab_id: 1,
            type_ahead: (String::new(), Instant::now()),
            title: String::new(),
            snapshot: crate::snapshot::Snapshot::from_env(),
            saved_json: saved.to_json(),
            last_save: Instant::now(),
            save_error_shown: false,
            ops: crate::jobs::Ops::load(),
            storage: crate::storage_ui::Storage::default(),
            drive_health: Default::default(),
            search: crate::search_ui::SearchState::default(),
            index: Default::default(),
            content: Default::default(),
            snippets: Default::default(),
            preview: crate::preview_ui::PreviewState::default(),
            archive: crate::archive_ui::ArchiveState::default(),
            external_launches: Default::default(),
            tips: Default::default(),
            details: Default::default(),
            icons: Default::default(),
            ctx,
        };
        let mut startup_notices: Vec<_> =
            [app.restore_linux_mounts(), app.restore_saved_searches()]
                .into_iter()
                .filter_map(Result::err)
                .collect();
        if !app.settings.long_paths_offered {
            match crate::tools::long_paths_enabled() {
                Ok(false) => {
                    app.settings.long_paths_offered = true;
                    startup_notices.push(
                        "Windows' long-path support is off, so programs opened from here may fail on paths over 260 characters. Turn it on in Settings › Components.".to_owned(),
                    );
                }
                Ok(true) => {}
                Err(error) => startup_notices.push(error),
            }
        }
        if !startup_notices.is_empty() {
            app.notify(startup_notices.join("\n"));
        }
        app.apply_settings(&app.ctx.clone());
        let fresh = saved.sides.is_empty();
        let home = match app.settings.startup {
            Startup::LastFolder => app.recent.first().cloned().unwrap_or(home),
            Startup::Home => home,
            Startup::ThisPc => lucis_rover_core::path::this_pc(),
        };
        for i in 0..2 {
            let state = saved.sides.get(i).cloned().unwrap_or_default();
            let tabs: Vec<Tab> = state
                .tabs
                .into_iter()
                .enumerate()
                .map(|(k, p)| {
                    let query = state.searches.get(k).filter(|q| !q.is_empty());
                    let label = query.and_then(|q| app.search_folders.name_of(&p, q));
                    let mut tab = app.make_tab(p, true);
                    if let (Some(q), Some(label)) = (query, label) {
                        tab.search.text = q.clone();
                        tab.search.label = Some(label);
                        tab.search.now();
                    }
                    tab
                })
                .collect();
            let first = match (&open, fresh && i == 0) {
                (Some(p), true) => p.clone(),
                _ => home.clone(),
            };
            let tabs = TabSet::from_vec(tabs, state.active)
                .unwrap_or_else(|| TabSet::new(app.make_tab(first, true)));
            app.sides[i].tabs = tabs;
        }
        // A folder from the command line goes to the active side, reusing a tab already showing it.
        if let Some(p) = open
            && !fresh
        {
            let s = app.active;
            let existing = app.sides[s]
                .tabs
                .iter()
                .position(|t| t.path() == Some(p.as_path()));
            match existing {
                Some(i) => {
                    app.sides[s].tabs.activate(i);
                }
                None => app.open_tab(s, p, true),
            }
        }
        app.load_places();
        app.start_update_check();
        app.cloud_start();
        app.plugins_scan();
        app.load_storage();
        app
    }
}
