//! Application state and coordination: sides (panes) holding tabs, session persistence,
//! keyboard dispatch and commands. Rendering lives in `side.rs`, `sidebar.rs` and `palette.rs`.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, CentralPanel, CursorIcon, Event, Frame, Key, Modifiers, Panel, PointerButton, Rect,
    Sense, Stroke, Ui, UiBuilder, ViewportCommand,
};
use lucis_rover_core::{
    format,
    group::GroupBy,
    pane::{LoadState, Pane, ViewOptions},
    path::display_path,
    sort::{SortOptions, SortSpec},
    tabs::TabSet,
};

use crate::{
    commands::Cmd,
    palette::{Palette, PaletteMode},
    session::{self, Session, SideState},
    settings::{FolderView, OpenFolders, Settings, Startup, ThemeChoice, ViewMode},
    sidebar::Places,
    theme::Theme,
    watch::FolderWatch,
    win,
};
use lucis_rover_ops::step::LinkKind;

const THEME_POLL: Duration = Duration::from_secs(2);
pub(crate) const NOTICE_TIME: Duration = Duration::from_secs(6);
const MAX_OPEN_AT_ONCE: usize = 32;
const MAX_CLOSED: usize = 25;
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
/// Default height of the terminal panel.
const TERM_H: f32 = 260.0;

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

/// One tab: a folder view plus its change watcher.
pub(crate) struct Tab {
    /// Stable id so each tab keeps its own scroll position.
    pub id: u64,
    pub pane: Pane,
    pub watch: FolderWatch,
    /// Restored tabs load lazily the first time they're shown.
    pending: Option<PathBuf>,
    seen: Option<PathBuf>,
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
    pub(crate) places: Option<Places>,
    pub(crate) tree: crate::navtree::NavTree,
    pub(crate) column_cache: crate::columns::ColumnCache,
    pub(crate) bookmarks: crate::bookmarks::Bookmarks,
    pub(crate) group_rename: Option<crate::sidebar::GroupRename>,
    /// Recording or confirming a shortcut on the Keyboard settings page.
    pub(crate) shortcut_edit: crate::settings_ui::ShortcutEdit,
    saved_bookmarks: String,
    pub(crate) tags: crate::tags::Tags,
    saved_tags: String,
    pub(crate) git: crate::git::Git,
    pub(crate) term: Option<crate::terminal::Term>,
    pub(crate) term_open: bool,
    /// The terminal had keyboard focus last frame (so app shortcuts stand aside).
    pub(crate) term_focused: bool,
    pub(crate) term_focus_request: bool,
    pub(crate) term_restart: bool,
    pub(crate) workspaces: crate::workspaces::Workspaces,
    saved_workspaces: String,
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
    pub(crate) props: Option<crate::props_ui::PropsWindow>,
    /// First file picked for "Compare files", waiting for the second.
    pub(crate) diff_pick: Option<PathBuf>,
    pub(crate) star_rect: Rect,
    pub(crate) network_places: Vec<session::NetPlace>,
    pub(crate) network: crate::network_ui::NetworkState,
    pub(crate) cloud: crate::cloud_ui::CloudState,
    pub(crate) plugins: crate::plugins_ui::PluginState,
    pub(crate) components: crate::components::Components,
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
    applied: Option<Settings>,
    theme_poll: Instant,
    /// Last applied backdrop: (material, dark frame, material active).
    backdrop: Option<(crate::settings::Backdrop, bool, bool)>,
    saved_settings: String,
    pub(crate) settings_open: bool,
    pub(crate) folder_views: Vec<(PathBuf, FolderView)>,
    pub(crate) notice: Option<(String, Instant)>,
    pub(crate) palette: Option<Palette>,
    pub(crate) fonts: crate::fonts::Fonts,
    pub(crate) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    closed: Vec<PathBuf>,
    next_tab_id: u64,
    type_ahead: (String, Instant),
    title: String,
    snapshot: Option<crate::snapshot::Snapshot>,
    saved_json: String,
    last_save: Instant,
    save_error_shown: bool,
    pub(crate) ops: crate::jobs::Ops,
    pub(crate) storage: crate::storage_ui::Storage,
    pub(crate) drive_health: Option<crate::health_ui::HealthView>,
    pub(crate) search: crate::search_ui::SearchState,
    pub(crate) index: crate::index_svc::IndexService,
    pub(crate) content: crate::content_svc::ContentService,
    /// Matching lines of `content:` results.
    pub(crate) snippets: crate::content_svc::Snippets,
    pub(crate) preview: crate::preview_ui::PreviewState,
    pub(crate) archive: crate::archive_ui::ArchiveState,
    pub(crate) tips: crate::tips::FolderTips,
    pub(crate) details: crate::details::DetailsState,
    pub(crate) icons: crate::icons::Icons,
    pub(crate) shell: crate::shellmenu::ShellHost,
    /// Set while running commands fired by the keyboard.
    by_keyboard: bool,
}

impl App {
    /// `open` is a folder from the command line; it's added as a tab on top of the restored session.
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>, home: PathBuf) -> Self {
        let ctx = cc.egui_ctx.clone();
        crate::keyhook::install(cc, &ctx);
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        let (tx, rx) = mpsc::channel();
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
            places: None,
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
            props: None,
            diff_pick: None,
            compare: None,
            star_rect: Rect::NOTHING,
            network_places: saved.network_places.clone(),
            network: Default::default(),
            cloud: crate::cloud_ui::CloudState::new(&ctx),
            plugins: Default::default(),
            components: {
                let ctx = ctx.clone();
                crate::components::Components::new(move || ctx.request_repaint())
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
            fonts: crate::fonts::Fonts::install(&ctx),
            shell: crate::shellmenu::ShellHost::start(tx.clone(), ctx.clone()),
            by_keyboard: false,
            tx,
            rx,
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
            drive_health: None,
            search: crate::search_ui::SearchState::default(),
            index: Default::default(),
            content: Default::default(),
            snippets: Default::default(),
            preview: crate::preview_ui::PreviewState::default(),
            archive: crate::archive_ui::ArchiveState::default(),
            tips: Default::default(),
            details: Default::default(),
            icons: Default::default(),
            ctx,
        };
        let restore_errors: Vec<_> = [app.restore_linux_mounts(), app.restore_saved_searches()]
            .into_iter()
            .filter_map(Result::err)
            .collect();
        if !restore_errors.is_empty() {
            app.notify(restore_errors.join("\n"));
        }
        if !app.settings.long_paths_offered && !crate::components::long_paths_enabled() {
            app.settings.long_paths_offered = true;
            app.notify(
                "Windows' long-path support is off, so programs opened from here may fail on paths over 260 characters. Turn it on in Settings › Components.",
            );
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

    pub(crate) fn make_tab(&mut self, path: PathBuf, lazy: bool) -> Tab {
        let c = self.ctx.clone();
        let mut pane = Pane::new(move || c.request_repaint());
        pane.set_options(self.view_options());
        let pending = if lazy {
            Some(path)
        } else {
            pane.navigate(path);
            None
        };
        self.next_tab_id += 1;
        Tab {
            id: self.next_tab_id,
            pane,
            watch: FolderWatch::new(),
            pending,
            seen: None,
            view: self.settings.default_view,
            view_for: None,
            search: Default::default(),
        }
    }

    pub(crate) fn view_options(&self) -> ViewOptions {
        let s = &self.settings;
        ViewOptions {
            show_hidden: s.show_hidden,
            show_protected: s.show_protected,
            sort: SortOptions {
                folders_first: s.folders_first,
                natural: s.natural_sort,
            },
        }
    }

    /// Applies changed settings: theme, number formats and every pane's listing options. The
    /// system theme is re-read every couple of seconds so switching Windows' mode follows along.
    pub(crate) fn apply_settings(&mut self, ctx: &egui::Context) {
        let changed = self.applied.as_ref() != Some(&self.settings);
        if self.applied.as_ref().map(|a| &a.shortcuts) != Some(&self.settings.shortcuts) {
            crate::keymap::install(ctx, crate::keymap::Keymap::new(&self.settings.shortcuts));
        }
        let s = &self.settings;
        let poll = (s.theme == ThemeChoice::System
            || s.accent == crate::settings::AccentSource::Windows)
            && self.theme_poll.elapsed() >= THEME_POLL;
        if changed || poll {
            self.theme_poll = Instant::now();
            let dark = Theme::is_dark(s.theme);
            crate::shellmenu::set_dark(dark);
            let want = (s.backdrop, dark);
            if self.backdrop.is_none_or(|(b, d, _)| (b, d) != want) {
                let hwnd = crate::keyhook::main_window();
                let active = crate::chrome::apply_backdrop(hwnd, s.backdrop, dark);
                if !hwnd.0.is_null() {
                    self.backdrop = Some((s.backdrop, dark, active));
                }
            }
            let active = self.backdrop.is_some_and(|(_, _, a)| a);
            let theme = Theme::resolve(s, active);
            if changed || theme != Theme::get(ctx) {
                theme.install(ctx);
            }
        }
        if !changed {
            return;
        }
        let s = &self.settings;
        self.fonts.set_choice(ctx, s.font, s.icon_set);
        let zoom = s.ui_scale as f32 / 100.0;
        if self
            .applied
            .as_ref()
            .is_none_or(|a| a.ui_scale != s.ui_scale)
        {
            ctx.set_zoom_factor(zoom);
        }
        let listing_changed = self.applied.as_ref().is_none_or(|a| {
            a.show_hidden != self.settings.show_hidden
                || a.show_protected != self.settings.show_protected
        });
        if listing_changed {
            self.tree.invalidate();
            self.column_cache.invalidate();
        }
        self.index
            .configure(self.settings.index_enabled, self.settings.index_admin, ctx);
        self.content.configure(
            self.settings.content_index,
            self.index.shared(),
            &self.settings.content_exclude,
            ctx,
        );
        format::set_size_units(self.settings.size_units);
        format::set_date_style(self.settings.date_style);
        let options = self.view_options();
        for side in &mut self.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.set_options(options);
            }
        }
        self.plugins_sync();
        self.applied = Some(self.settings.clone());
    }

    /// Whether a Windows backdrop material is currently showing.
    pub(crate) fn backdrop_active(&self) -> bool {
        self.backdrop.is_some_and(|(_, _, a)| a)
    }

    /// Records the active tab's sort, grouping and view for its folder.
    pub(crate) fn remember_view(&mut self, s: usize) {
        if !self.settings.remember_views {
            return;
        }
        let tab = self.sides[s].tabs.active();
        let Some(path) = tab.pane.current().map(Path::to_path_buf) else {
            return;
        };
        let view = FolderView {
            sort: tab.pane.sort(),
            group: tab.pane.group_by(),
            view: tab.view,
        };
        session::remember_view(&mut self.folder_views, &path, view);
    }

    pub(crate) fn set_view(&mut self, s: usize, view: ViewMode) {
        self.sides[s].tabs.active_mut().view = view;
        self.remember_view(s);
    }

    pub(crate) fn set_sort(&mut self, s: usize, sort: SortSpec) {
        self.pane_mut(s).set_sort(sort);
        self.remember_view(s);
    }

    pub(crate) fn set_group(&mut self, s: usize, by: GroupBy) {
        self.pane_mut(s).set_group_by(by);
        self.remember_view(s);
    }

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

    fn visible_sides(&self) -> std::ops::Range<usize> {
        0..if self.split { 2 } else { 1 }
    }

    pub(crate) fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    // ---- tabs and navigation --------------------------------------------------

    pub(crate) fn navigate(&mut self, side: usize, path: PathBuf) {
        self.sides[side].address = None;
        if self.open_outside(&path) {
            return;
        }
        self.pane_mut(side).navigate(path);
    }

    /// Opens `path` in a new tab next to the active one.
    pub(crate) fn open_tab(&mut self, side: usize, path: PathBuf, activate: bool) {
        if self.open_outside(&path) {
            return;
        }
        let tab = self.make_tab(path, false);
        self.sides[side].tabs.insert_after_active(tab, activate);
    }

    pub(crate) fn close_tab(&mut self, side: usize, index: usize) {
        if let Some(tab) = self.sides[side].tabs.close(index) {
            if let Some(p) = tab.path() {
                self.closed.push(p.to_path_buf());
                if self.closed.len() > MAX_CLOSED {
                    self.closed.remove(0);
                }
            }
        } else if self.split {
            // Closing the last tab of a side closes dual-pane mode, like closing a split editor.
            self.split = false;
            if side == 0 {
                self.sides.swap(0, 1);
            }
            self.active = 0;
        }
    }

    /// Moves a tab within or between sides (drag and drop).
    pub(crate) fn move_tab(&mut self, from: (usize, usize), to: (usize, usize)) {
        if from.0 == to.0 {
            self.sides[from.0].tabs.move_tab(from.1, to.1);
        } else if let Some(tab) = self.sides[from.0].tabs.close(from.1) {
            self.sides[to.0].tabs.insert(to.1, tab, true);
            self.active = to.0;
        }
    }

    /// Enter / double-click: open the folder under the cursor, or open the selected files.
    pub(crate) fn activate(&mut self, side: usize) {
        if let Some(e) = self.pane(side).cursor_entry() {
            if e.is_dir {
                let p = e.path.clone();
                self.open_folder(side, p);
                return;
            }
            if crate::archive::is_supported(&e.path) {
                self.open_archive(e.path.clone());
                return;
            }
        }
        let files: Vec<PathBuf> = self
            .pane(side)
            .selected_entries()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if files.len() > MAX_OPEN_AT_ONCE {
            self.notify(format!(
                "Select at most {MAX_OPEN_AT_ONCE} files to open at once."
            ));
            return;
        }
        self.open_files(files);
    }

    /// Opens a folder from the file list, honoring the "Open each folder in…" setting.
    pub(crate) fn open_folder(&mut self, side: usize, path: PathBuf) {
        match self.settings.open_folders {
            OpenFolders::SameTab => self.navigate(side, path),
            OpenFolders::NewTab => self.open_tab(side, path, true),
            OpenFolders::NewWindow => {
                let spawned = crate::update::launch_exe()
                    .and_then(|exe| std::process::Command::new(exe).arg(&path).spawn());
                if let Err(e) = spawned {
                    self.notify(format!("Couldn't open a new window: {e}"));
                }
            }
        }
    }

    pub(crate) fn open_files(&self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            for f in files {
                if let Err(e) = win::shell_open(&f) {
                    let name = f
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let _ = tx.send(Msg::Notice(format!("Couldn't open \"{name}\": {e}")));
                    ctx.request_repaint();
                }
            }
        });
    }

    fn open_with_selected(&mut self, side: usize) {
        let selected: Vec<_> = self.pane(side).selected_entries().collect();
        let path = match selected.as_slice() {
            [entry] if !entry.is_dir => entry.path.clone(),
            [] => {
                self.notify("Select one file to choose an application.");
                return;
            }
            [_] => {
                self.notify("Open with works with files, not folders.");
                return;
            }
            _ => {
                self.notify("Open with works with one file at a time.");
                return;
            }
        };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            if let Err(error) = win::shell_verb(&path, "openas") {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let _ = tx.send(Msg::Notice(format!(
                    "Couldn't show Open with for \"{name}\": {error}"
                )));
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn is_bookmarked(&self, path: Option<&Path>) -> bool {
        self.bookmarks.contains(path)
    }

    /// Opens a bookmark: folders in the active pane, files with their default app.
    pub(crate) fn open_bookmark(&mut self, path: PathBuf) {
        if path.is_file() {
            self.open_files(vec![path]);
        } else {
            self.navigate(self.active, path);
        }
    }

    pub(crate) fn set_show_hidden(&mut self, show: bool) {
        self.settings.show_hidden = show;
        self.tree.invalidate();
        self.column_cache.invalidate();
        let ctx = self.ctx.clone();
        self.apply_settings(&ctx);
    }

    pub(crate) fn begin_address_edit(&mut self, side: usize) {
        let text = self
            .location(side)
            .map(|p| display_path(&p))
            .unwrap_or_default();
        self.sides[side].address = Some(text);
        self.sides[side].focus_address = true;
    }

    // ---- commands -------------------------------------------------------------

    pub(crate) fn run(&mut self, cmd: Cmd) {
        let s = self.active;
        match cmd {
            Cmd::Back => self.pane_mut(s).back(1),
            Cmd::Forward => self.pane_mut(s).forward(1),
            Cmd::Up => self.pane_mut(s).up(),
            Cmd::Refresh => {
                self.git.forget_roots();
                if let Some(dir) = self.current(s) {
                    self.icons.forget_files(&dir);
                    self.folder_sizes_refresh(&dir);
                } else if let Some(p) = self.location(s) {
                    self.refresh_page(&p);
                } else {
                    self.load_places();
                }
                self.pane_mut(s).refresh();
            }
            Cmd::EditAddress => self.begin_address_edit(s),
            Cmd::Filter => self.sides[s].focus_filter = true,
            Cmd::ToggleHidden => self.set_show_hidden(!self.settings.show_hidden),
            Cmd::OpenSettings => self.settings_open = !self.settings_open,
            Cmd::ViewDetails => self.set_view(s, ViewMode::Details),
            Cmd::ViewSmallIcons => self.set_view(s, ViewMode::SmallIcons),
            Cmd::ViewMediumIcons => self.set_view(s, ViewMode::MediumIcons),
            Cmd::ViewLargeIcons => self.set_view(s, ViewMode::LargeIcons),
            Cmd::ViewColumns => self.set_view(s, ViewMode::Columns),
            Cmd::ToggleDetailsPane => self.settings.details_pane = !self.settings.details_pane,
            Cmd::SelectAll => self.pane_mut(s).select_all(),
            Cmd::NewTab => {
                let p = self.location(s).or_else(dirs::home_dir);
                if let Some(p) = p {
                    self.open_tab(s, p, true);
                }
            }
            Cmd::CloseTab => {
                let i = self.sides[s].tabs.active_index();
                self.close_tab(s, i);
            }
            Cmd::ReopenTab => match self.closed.pop() {
                Some(p) => self.open_tab(s, p, true),
                None => self.notify("No recently closed tabs."),
            },
            Cmd::NextTab => self.sides[s].tabs.cycle(1),
            Cmd::PrevTab => self.sides[s].tabs.cycle(-1),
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
                self.split = !self.split;
                self.active = if self.split { 1 } else { 0 };
            }
            Cmd::SwitchSide => {
                if self.split {
                    self.active = 1 - self.active;
                } else {
                    self.split = true;
                    self.active = 1;
                }
            }
            Cmd::ShowInOtherSide => {
                if let Some(p) = self.location(s) {
                    self.split = true;
                    self.navigate(1 - s, p);
                }
            }
            Cmd::SwapSides => {
                if self.split {
                    self.sides.swap(0, 1);
                    self.active = 1 - self.active;
                }
            }
            Cmd::ToggleFavorite => {
                if let Some(p) = self.current(s) {
                    let at = self.star_rect;
                    self.edit_bookmark(p, at);
                }
            }
            Cmd::Terminal => {
                if let Some(dir) = self.current(s) {
                    let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                    thread::spawn(move || {
                        if let Err(e) = win::open_terminal(&dir) {
                            let _ = tx.send(Msg::Notice(e));
                            ctx.request_repaint();
                        }
                    });
                }
            }
            Cmd::CommandPalette => self.palette = Some(Palette::new(PaletteMode::Commands)),
            Cmd::GoTo => self.palette = Some(Palette::new(PaletteMode::GoTo)),
            Cmd::OpenStorage => self.open_storage(),
            Cmd::RunAsAdmin => self.run_as_admin(s),
            Cmd::GoNetwork => self.navigate(s, lucis_rover_core::path::network()),
            Cmd::MapNetworkDrive => self.open_map_dialog(None),
            Cmd::AddCloudConnection => self.open_cloud_dialog(None),
            Cmd::DisconnectNetworkDrive => self.network.disconnect_open = true,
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
            Cmd::Trash => self.trash_selected(s, !self.settings.use_recycle_bin),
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
            Cmd::ClearBasket => self.basket.clear(),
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
                    self.shell.send(if cmd == Cmd::WindowsProperties {
                        Request::Verb {
                            target,
                            verb: "properties",
                        }
                    } else {
                        Request::Menu {
                            target,
                            extended: self.ctx.input(|i| i.modifiers.shift) && !self.by_keyboard,
                            at: self.by_keyboard.then(|| self.menu_anchor(s, items)),
                        }
                    });
                }
            }
        }
    }

    /// Client-area pixel position for a keyboard-opened menu: under the focused item, else the
    /// top of the list.
    fn menu_anchor(&self, s: usize, items: bool) -> (i32, i32) {
        let side = &self.sides[s];
        let p = match side.cursor_rect {
            Some(r) if items && side.rect.contains(r.center()) => {
                r.left_bottom() + egui::vec2(40.0, 0.0)
            }
            _ => side.rect.left_top() + egui::vec2(40.0, 140.0),
        };
        let ppp = self.ctx.pixels_per_point();
        ((p.x * ppp) as i32, (p.y * ppp) as i32)
    }

    /// The selected items (one folder's worth, as the shell requires) or else the current folder.
    fn shell_target(&mut self, s: usize, items: bool) -> Option<crate::shellmenu::Target> {
        use crate::shellmenu::Target;
        if items {
            let selected: Vec<PathBuf> = self
                .pane(s)
                .selected_entries()
                .map(|e| e.path.clone())
                .collect();
            if let Some(parent) = selected
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
            {
                let total = selected.len();
                let same: Vec<PathBuf> = selected
                    .into_iter()
                    .filter(|p| p.parent() == Some(parent.as_path()))
                    .collect();
                if same.len() < total {
                    self.notify(
                        "Windows shows one folder's items at a time; using the first folder's.",
                    );
                }
                return Some(Target::Items(same));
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

    // ---- per-frame work ---------------------------------------------------------

    fn drain_messages(&mut self) {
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

    /// Polls listings, starts lazy tabs, follows folder changes, and records recent folders.
    fn update_tabs(&mut self) {
        let ctx = self.ctx.clone();
        let visible = self.visible_sides();
        let remember = self.settings.remember_views;
        let default_view = self.settings.default_view;
        if self.settings.git_status {
            for si in visible.clone() {
                let side = &self.sides[si];
                if let Some(p) = side.tabs.active().pane.current() {
                    self.git.poll(p, &self.tx, &ctx);
                }
            }
        }
        for (si, side) in self.sides.iter_mut().enumerate() {
            let active = side.tabs.active_index();
            for (ti, tab) in side.tabs.iter_mut().enumerate() {
                let shown = visible.contains(&si) && ti == active;
                if shown && let Some(p) = tab.pending.take() {
                    tab.pane.navigate(p);
                }
                tab.pane.poll();
                let cur = tab
                    .pane
                    .current()
                    .filter(|p| !lucis_rover_core::path::is_page(p));
                if remember && cur.is_some() && cur != tab.view_for.as_deref() {
                    let cur = cur.map(Path::to_path_buf);
                    let saved = cur
                        .as_ref()
                        .and_then(|c| self.folder_views.iter().find(|(p, _)| p == c));
                    let v = saved.map(|(_, v)| *v).unwrap_or(FolderView {
                        sort: SortSpec::default(),
                        group: GroupBy::None,
                        view: default_view,
                    });
                    tab.pane.set_sort(v.sort);
                    tab.pane.set_group_by(v.group);
                    tab.view = v.view;
                    tab.view_for = cur;
                }
                if tab.pending.is_none() {
                    let folder = tab
                        .pane
                        .current()
                        .filter(|p| !lucis_rover_core::path::is_page(p));
                    tab.watch.follow(folder, &ctx);
                }
                // Hidden tabs keep the change flag and refresh once they're shown again.
                if shown
                    && !matches!(tab.pane.state(), LoadState::Loading)
                    && tab.watch.take_due(&ctx)
                {
                    tab.pane.refresh();
                }
                let cur = tab
                    .pane
                    .current()
                    .filter(|p| !lucis_rover_core::path::is_page(p));
                if cur.is_some() && cur != tab.seen.as_deref() {
                    let cur = cur.map(Path::to_path_buf);
                    if matches!(tab.pane.state(), LoadState::Ready { .. })
                        && let Some(p) = &cur
                    {
                        session::push_recent(&mut self.recent, p);
                        if self.settings.frequent_folders {
                            session::record_visit(&mut self.visits, p, session::now_secs());
                        }
                        tab.seen = cur;
                    }
                }
            }
        }
    }

    /// Clicking anywhere in a pane makes it the active one (uses last frame's layout).
    fn activate_side_under_pointer(&mut self, ctx: &egui::Context) {
        if !self.split {
            return;
        }
        let pos = ctx.input(|i| {
            (i.pointer.any_pressed() || i.pointer.button_pressed(PointerButton::Extra1))
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(pos) = pos
            && let Some(s) = (0..2).find(|&s| self.sides[s].rect.contains(pos))
        {
            self.active = s;
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let mut fired = Vec::new();
        let mut tab_index = None;
        let mut bookmark_key = None;
        let mut workspace_key = None;
        let plugin_keys = if typing {
            Vec::new()
        } else {
            crate::plugins_ui::shortcuts()
        };
        let mut plugin_fired = Vec::new();
        let keymap = crate::keymap::get(ctx);
        ctx.input_mut(|i| {
            for (info, keys) in keymap.iter() {
                if (info.global || !typing) && keys.iter().any(|k| crate::keymap::consume(i, k)) {
                    fired.push(info.cmd);
                }
            }
            for (r, sc) in &plugin_keys {
                if i.consume_shortcut(sc) {
                    plugin_fired.push(r.clone());
                }
            }
            if i.pointer.button_pressed(PointerButton::Extra1) {
                fired.push(Cmd::Back);
            } else if i.pointer.button_pressed(PointerButton::Extra2) {
                fired.push(Cmd::Forward);
            }
            const DIGITS: [Key; 9] = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ];
            for (n, key) in DIGITS.into_iter().enumerate() {
                // Ctrl+Alt+digit opens a bookmark; check it first, Ctrl+digit would match too.
                if i.consume_key(Modifiers::ALT | Modifiers::SHIFT, key) {
                    workspace_key = Some(n);
                } else if i.consume_key(Modifiers::COMMAND | Modifiers::ALT, key) {
                    bookmark_key = Some(n as u8 + 1);
                } else if i.consume_key(Modifiers::COMMAND, key) {
                    tab_index = Some(n);
                }
            }
        });
        for r in plugin_fired {
            self.run_plugin(&r, lucis_rover_plugins::Place::Palette);
        }
        self.by_keyboard = true;
        for cmd in fired {
            self.run(cmd);
        }
        self.by_keyboard = false;
        if let Some(n) = workspace_key {
            self.open_workspace_by_number(n);
        }
        if let Some(n) = bookmark_key {
            match self.bookmarks.by_shortcut(n) {
                Some(b) => {
                    let p = b.path.clone();
                    self.open_bookmark(p);
                }
                None => self.notify(format!("No bookmark uses Ctrl+Alt+{n}")),
            }
        }
        if let Some(n) = tab_index {
            let tabs = &mut self.sides[self.active].tabs;
            // Ctrl+9 is always the last tab, as in browsers.
            let i = if n == 8 { tabs.len() - 1 } else { n };
            tabs.activate(i);
        }
        if typing {
            return;
        }
        self.list_keys(ctx);
    }

    /// Keys for moving through the file list; only while no text field has focus.
    fn list_keys(&mut self, ctx: &egui::Context) {
        let s = self.active;
        let height = self.sides[s].rect.height();
        let row = Theme::get(ctx).row;
        let rows = if height.is_finite() {
            (height / row) as isize
        } else {
            0
        };
        let view = self.sides[s].tabs.active().view;
        let columns = view == ViewMode::Columns;
        let grid = view != ViewMode::Details && !columns;
        let cols = self.sides[s].grid_cols.max(1) as isize;
        let (step, page) = if grid {
            (cols, (rows / 3).max(1) * cols)
        } else {
            (1, rows.saturating_sub(6).max(1))
        };
        let mut activate = false;
        let mut enter: Option<PathBuf> = None;
        let mut text = String::new();
        let p = &mut self.sides[s].tabs.active_mut().pane;
        ctx.input_mut(|i| {
            let m = i.modifiers;
            let (shift, ctrl) = (m.shift, m.command);
            if i.key_pressed(Key::ArrowDown) {
                p.move_cursor(step, shift, ctrl);
            } else if i.key_pressed(Key::ArrowUp) {
                p.move_cursor(-step, shift, ctrl);
            } else if grid && !m.alt && i.key_pressed(Key::ArrowRight) {
                p.move_cursor(1, shift, ctrl);
            } else if grid && !m.alt && i.key_pressed(Key::ArrowLeft) {
                p.move_cursor(-1, shift, ctrl);
            } else if columns && !m.alt && i.key_pressed(Key::ArrowLeft) {
                // Column view: Left steps out to the parent column, Right into the folder.
                if p.can_go_up() {
                    p.up();
                }
            } else if columns && !m.alt && i.key_pressed(Key::ArrowRight) {
                enter = p
                    .cursor_entry()
                    .filter(|e| e.is_dir)
                    .map(|e| e.path.clone());
            } else if i.key_pressed(Key::PageDown) {
                p.move_cursor(page, shift, ctrl);
            } else if i.key_pressed(Key::PageUp) {
                p.move_cursor(-page, shift, ctrl);
            } else if i.key_pressed(Key::Home) && !p.is_empty() {
                p.cursor_to(0, shift, ctrl);
            } else if i.key_pressed(Key::End) && !p.is_empty() {
                p.cursor_to(p.len() - 1, shift, ctrl);
            } else if i.consume_key(Modifiers::COMMAND, Key::Space) {
                p.toggle_at_cursor();
            } else if i.key_pressed(Key::Enter) {
                activate = true;
            } else if i.key_pressed(Key::Backspace) {
                p.back(1);
            } else if i.key_pressed(Key::Escape) {
                if p.filter().is_empty() {
                    p.clear_selection();
                } else {
                    p.set_filter(String::new());
                }
            }
            if !m.command && !m.alt {
                for e in &i.events {
                    if let Event::Text(t) = e {
                        text.push_str(t);
                    }
                }
            }
        });
        if activate {
            self.activate(s);
        }
        if let Some(dir) = enter {
            self.navigate(s, dir);
        }
        if !text.is_empty() && !(self.type_ahead.0.is_empty() && text.trim().is_empty()) {
            if self.type_ahead.1.elapsed() > Duration::from_millis(900) {
                self.type_ahead.0.clear();
            }
            self.type_ahead.0.push_str(&text.to_lowercase());
            self.type_ahead.1 = Instant::now();
            let prefix = self.type_ahead.0.clone();
            self.pane_mut(s).select_by_prefix(&prefix);
        }
    }

    /// Opens this folder in a new elevated window, after the UAC prompt.
    /// Startup: tidy old versions, then look for an update unless the user checks by hand.
    fn start_update_check(&mut self) {
        use crate::settings::UpdateCheck;
        if crate::update::layout().is_none() {
            return;
        }
        crate::update::housekeeping(self.settings.keep_versions as usize);
        if self.settings.update_check != UpdateCheck::Manual {
            self.updater.check(
                crate::update::Source::from_settings(&self.settings),
                self.settings.update_check == UpdateCheck::Auto,
                true,
            );
        }
    }

    /// Closes this window and starts the current version (the launcher picks it).
    pub(crate) fn restart_app(&mut self) {
        self.restart_on_exit = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn run_as_admin(&mut self, s: usize) {
        if win::is_elevated() {
            self.notify("This window is already running as administrator.".to_owned());
            return;
        }
        let folder = self.current(s);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            if let Err(e) = win::relaunch_elevated(folder.as_deref()) {
                let _ = tx.send(Msg::Notice(e));
                ctx.request_repaint();
            }
        });
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let tab = self.sides[self.active].tabs.active();
        let app = if win::is_elevated() {
            "Lucis Rover File Manager (Administrator)"
        } else {
            "Lucis Rover File Manager"
        };
        let title = match tab.path() {
            Some(p) if self.settings.full_path_title => format!("{} — {app}", display_path(p)),
            Some(_) => format!("{} — {app}", tab.title()),
            None => app.to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    // ---- session ----------------------------------------------------------------

    fn session(&self) -> Session {
        Session {
            version: Session::VERSION,
            sides: self
                .sides
                .iter()
                .map(|s| SideState {
                    tabs: s
                        .tabs
                        .iter()
                        .filter_map(|t| t.path().map(Path::to_path_buf))
                        .collect(),
                    active: s.tabs.active_index(),
                    searches: s
                        .tabs
                        .iter()
                        .map(|t| {
                            if t.search.label.is_some() {
                                t.search.text.clone()
                            } else {
                                String::new()
                            }
                        })
                        .collect(),
                })
                .collect(),
            split: self.split,
            split_ratio: self.split_ratio,
            active_side: self.active,
            // Bookmarks live in bookmarks.json now.
            favorites: Vec::new(),
            recent: self.recent.clone(),
            visits: self.visits.clone(),
            show_hidden: self.settings.show_hidden,
            folder_views: self.folder_views.clone(),
            network_places: self.network_places.clone(),
            basket: self.basket.clone(),
        }
    }

    fn save_session(&mut self, force: bool) {
        if !force && self.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.last_save = Instant::now();
        let settings = self.settings.to_json();
        if settings != self.saved_settings {
            match Settings::save_json(&settings) {
                Ok(()) => self.saved_settings = settings,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save settings: {e}"));
                }
                Err(_) => {}
            }
        }
        let bm = self.bookmarks.to_json();
        if bm != self.saved_bookmarks {
            match crate::bookmarks::Bookmarks::save_json(&bm) {
                Ok(()) => self.saved_bookmarks = bm,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save bookmarks: {e}"));
                }
                Err(_) => {}
            }
        }
        let tags = self.tags.to_json();
        if tags != self.saved_tags {
            match crate::tags::Tags::save_json(&tags) {
                Ok(()) => self.saved_tags = tags,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save tags: {e}"));
                }
                Err(_) => {}
            }
        }
        self.autosave_workspace();
        let ws = self.workspaces.to_json();
        if ws != self.saved_workspaces {
            match crate::workspaces::Workspaces::save_json(&ws) {
                Ok(()) => self.saved_workspaces = ws,
                Err(e) if !self.save_error_shown => {
                    self.save_error_shown = true;
                    self.notify(format!("Couldn't save workspaces: {e}"));
                }
                Err(_) => {}
            }
        }
        let json = self.session().to_json();
        if json == self.saved_json {
            return;
        }
        match Session::save_json(&json) {
            Ok(()) => self.saved_json = json,
            Err(e) if !self.save_error_shown => {
                self.save_error_shown = true;
                self.notify(format!("Couldn't save tabs: {e}"));
            }
            Err(_) => {}
        }
    }
    /// Two sides with a draggable splitter between them (double-click resets to half).
    fn split_layout(&mut self, ui: &mut Ui) {
        const GAP: f32 = 6.0;
        let mut full = ui.available_rect_before_wrap();
        if self.compare.as_ref().is_some_and(|c| c.inplace) {
            let bar = Rect::from_min_size(full.min, egui::vec2(full.width(), 38.0));
            self.compare_bar(ui, bar);
            full.min.y = bar.bottom();
        }
        let min = (full.width() / 2.0 - GAP).min(260.0);
        let x = (full.left() + full.width() * self.split_ratio)
            .clamp(full.left() + min, full.right() - min);
        let handle = Rect::from_x_y_ranges(x - GAP / 2.0..=x + GAP / 2.0, full.y_range());
        let resp = ui.interact(
            handle,
            ui.scope_id().with("splitter"),
            Sense::click_and_drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.split_ratio = ((p.x - full.left()) / full.width()).clamp(0.1, 0.9);
        }
        if resp.double_clicked() {
            self.split_ratio = 0.5;
        }
        let t = Theme::get(ui.ctx());
        let rects = [
            Rect::from_x_y_ranges(full.left()..=x, full.y_range()),
            Rect::from_x_y_ranges(x + 1.0..=full.right(), full.y_range()),
        ];
        for (s, r) in rects.into_iter().enumerate() {
            let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt(("side-ui", s)));
            child.set_clip_rect(r.intersect(ui.clip_rect()));
            self.side(&mut child, s);
        }
        let stroke = if resp.hovered() || resp.dragged() {
            Stroke::new(2.0, t.accent)
        } else {
            Stroke::new(1.0, t.line)
        };
        ui.painter().vline(x + 0.5, full.y_range(), stroke);
        ui.allocate_rect(full, Sense::hover());
    }
    fn classic_layout(&mut self, ui: &mut Ui, t: &Theme) {
        let t = *t;
        Panel::top("tabstrip")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.chrome_bg))
            .show(ui, |ui| self.tab_strip(ui, t.sidebar));
        Panel::top("navrow")
            .exact_size(56.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.surface_bg)
                    .inner_margin(egui::Margin::symmetric(18, 0)),
            )
            .show(ui, |ui| self.nav_row(ui));
        Panel::left("places")
            .resizable(true)
            .default_size(t.sidebar)
            .min_size(180.0)
            .max_size(360.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.chrome_bg).inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 12,
                bottom: 10,
            }))
            .show(ui, |ui| self.sidebar(ui));
        if self.ops.panel_visible() {
            Panel::bottom("transfers")
                .frame(Frame::new().fill(t.chrome_bg).inner_margin(10))
                .show(ui, |ui| self.transfers_panel(ui));
        }
        if self.term_open {
            Panel::bottom("terminal")
                .resizable(true)
                .default_size(TERM_H)
                .min_size(120.0)
                .max_size(ui.max_rect().height() * 0.7)
                .show_separator_line(false)
                .frame(Frame::new().fill(t.surface_bg))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    ui.painter()
                        .hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, t.line));
                    self.terminal_panel(ui);
                });
        }
        if self.search.open {
            Panel::right("search-drawer")
                .resizable(true)
                .default_size(crate::search_ui::DRAWER_W)
                .min_size(340.0)
                .max_size(620.0)
                .show_separator_line(false)
                .frame(Frame::new().fill(t.chrome_bg))
                .show(ui, |ui| self.search_drawer(ui));
        }
        CentralPanel::default()
            .frame(Frame::new().fill(t.surface_bg))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter()
                    .hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, t.line));
                ui.painter()
                    .vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0, t.line));
                if self.split {
                    self.split_layout(ui);
                } else {
                    self.side(ui, 0);
                }
            });
    }

    /// Liquid Glass: floating panels with gaps over the wallpaper; the sidebar runs from the
    /// tab bar down and the navigation row sits over the main sheet only.
    fn liquid_layout(&mut self, ui: &mut Ui, t: &Theme) {
        use crate::theme::glass_panel;
        let t = *t;
        let gap = 10;
        Panel::top("tabstrip")
            .exact_size(46.0)
            .show_separator_line(false)
            .frame(Frame::new())
            .show(ui, |ui| self.tab_strip(ui, t.sidebar));
        Panel::left("places")
            .resizable(true)
            .default_size(t.sidebar + 10.0)
            .min_size(190.0)
            .max_size(370.0)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: 0,
                top: 0,
                bottom: gap,
            }))
            .show(ui, |ui| {
                let r = ui.max_rect();
                glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                let mut c = ui.new_child(UiBuilder::new().max_rect(egui::Rect::from_min_max(
                    r.min + egui::vec2(8.0, 8.0),
                    r.max - egui::vec2(8.0, 8.0),
                )));
                c.set_clip_rect(r.intersect(ui.clip_rect()));
                self.sidebar(&mut c);
                ui.allocate_rect(r, Sense::hover());
            });
        Panel::top("navrow")
            .exact_size(52.0)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: gap,
                top: 0,
                bottom: 2,
            }))
            .show(ui, |ui| self.nav_row(ui));
        if self.ops.panel_visible() {
            Panel::bottom("transfers")
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    let mut c = ui.new_child(UiBuilder::new().max_rect(r.shrink(10.0)));
                    self.transfers_panel(&mut c);
                    let used = c.min_rect().height() + 20.0;
                    ui.allocate_space(egui::vec2(r.width(), used));
                });
        }
        if self.term_open {
            Panel::bottom("terminal")
                .resizable(true)
                .default_size(TERM_H)
                .min_size(120.0)
                .max_size(ui.max_rect().height() * 0.7)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: gap,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    self.terminal_panel(ui);
                });
        }
        if self.search.open {
            Panel::right("search-drawer")
                .resizable(true)
                .default_size(crate::search_ui::DRAWER_W + 10.0)
                .min_size(350.0)
                .max_size(630.0)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(egui::Margin {
                    left: 0,
                    right: gap,
                    top: 0,
                    bottom: gap,
                }))
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                    self.search_drawer(ui);
                });
        }
        CentralPanel::default()
            .frame(Frame::new().inner_margin(egui::Margin {
                left: gap,
                right: gap,
                top: 0,
                bottom: gap,
            }))
            .show(ui, |ui| {
                let r = ui.max_rect();
                glass_panel(ui.painter(), r, t.card_radius(), &t, 1.0);
                if self.split {
                    self.split_layout(ui);
                } else {
                    self.side(ui, 0);
                }
            });
    }
}

impl eframe::App for App {
    /// Transparent so a backdrop material or reduced opacity can show through the panels.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::update::frame_drawn();
        if let Some(n) = self.updater.take_notice() {
            self.notify(n);
        }
        crate::chrome::edge_resize(&ctx);
        self.drain_messages();
        self.drive_box_search();
        self.update_tabs();
        self.activate_side_under_pointer(&ctx);
        self.check_close(&ctx);
        self.handle_drops(&ctx);
        self.external_drag = ctx.input(|i| {
            (!i.raw.hovered_files.is_empty()).then(|| {
                i.raw
                    .hovered_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            })
        });
        self.watch_devices(&ctx);
        self.pump_queue();
        self.compare_tick();
        self.folder_sizes_tick(&ctx);
        self.cloud_tick();
        if self.ops.modal_open()
            || self.network.modal_open()
            || self.cloud.modal_open()
            || self.plugins.modal_open()
            || self.batch.is_some()
            || self.dups.is_some()
            || self.file_diff.is_some()
            || self.checksums.is_some()
            || self.pack.is_some()
            || self.search_folders.dialog.is_some()
            || self.group_rename.is_some()
            || self.props.is_some()
            || self.compare.as_ref().is_some_and(|c| c.window)
            || self.tag_editor.is_some()
            || self.ws_dialog.is_some()
            || self.shortcut_edit.capturing.is_some()
        {
            // Dialogs own the keyboard.
        } else if self.palette.is_some() {
            self.palette_keys(&ctx);
        } else if self.term_open && self.term_focused {
            // The terminal panel reads the keyboard itself.
        } else {
            self.handle_keys(&ctx);
        }
        self.update_title(&ctx);

        self.apply_settings(&ctx);
        self.drop_hover = None;
        let t = Theme::get(&ctx);
        crate::theme::paint_wallpaper(&ctx, &t);
        if t.liquid.is_some() {
            self.liquid_layout(ui, &t);
        } else {
            self.classic_layout(ui, &t);
        }
        self.bookmark_popup(&ctx);
        self.settings_window(&ctx);
        self.storage_window(&ctx);
        self.drive_health_window(&ctx);
        self.network_dialogs(&ctx);
        self.cloud_dialogs(&ctx);
        self.plugin_dialogs(&ctx);
        self.batch_rename_window(&ctx);
        self.dups_window(&ctx);
        self.disk_usage_window(&ctx);
        self.compare_window(&ctx);
        self.file_diff_window(&ctx);
        self.checksums_window(&ctx);
        self.pack_dialog(&ctx);
        self.search_folder_dialog(&ctx);
        self.group_rename_dialog(&ctx);
        self.props_window(&ctx);
        self.tag_editor_window(&ctx);
        self.ws_dialog_window(&ctx);
        self.preview_window(&ctx);
        self.archive_window(&ctx);
        self.palette_window(&ctx);
        self.ops_dialogs(&ctx);
        self.toast(&ctx);
        self.update_item_drag(&ctx);
        self.external_drag_badge(&ctx);
        crate::theme::glass_pass(&ctx);

        let loading = self
            .visible_sides()
            .any(|s| matches!(self.pane(s).state(), LoadState::Loading));
        if loading {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        self.icons.flush(&self.tx, &ctx);
        self.save_session(false);
        if let Some(s) = &mut self.snapshot {
            s.tick(&ctx);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::keyhook::inject(ctx, raw);
        if let Some(s) = &mut self.snapshot {
            s.inject(raw);
        } else {
            crate::dragdrop::track_external_drag(ctx, raw);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
        self.cloud.svc.shutdown();
        if self.restart_on_exit
            && let Err(e) = crate::update::spawn_launcher()
        {
            crate::win::show_error("Lucis Rover couldn't restart", &e.to_string());
        }
    }
}
