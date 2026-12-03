//! Application state and coordination: sides (panes) holding tabs, session persistence,
//! keyboard dispatch and commands. Rendering lives in `side.rs`, `sidebar.rs` and `palette.rs`.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, CentralPanel, CursorIcon, Event, Key, Modifiers, Panel, PointerButton, Rect, Sense, Ui,
    UiBuilder, ViewportCommand,
};
use myproject_core::{
    pane::{LoadState, Pane},
    path::display_path,
    tabs::TabSet,
};

use crate::{
    commands::{COMMANDS, Cmd},
    palette::{Palette, PaletteMode},
    session::{self, Session, SideState},
    sidebar::Places,
    watch::FolderWatch,
    win,
};

pub(crate) const ROW_HEIGHT: f32 = 30.0;
pub(crate) const NOTICE_TIME: Duration = Duration::from_secs(6);
const MAX_OPEN_AT_ONCE: usize = 32;
const MAX_CLOSED: usize = 25;
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) enum Msg {
    Places(Places),
    Notice(String),
    Completion(String, crate::palette::Completion),
    Job(u64, crate::jobs::JobEvent),
    Storage(Box<myproject_storage::Snapshot>),
    Ejected(char, Result<(), String>),
    StorageOperation(Result<String, String>),
    WslDistros(Result<Vec<String>, String>),
    LinuxMounted(
        myproject_storage::Disk,
        myproject_storage::Partition,
        String,
        Result<PathBuf, String>,
    ),
    LinuxUnmounted(
        myproject_storage::Disk,
        myproject_storage::Partition,
        String,
        Result<String, String>,
    ),
    SearchCompleted(Box<crate::search::SearchReport>),
    PreviewCompleted(u64, Result<crate::preview::PreviewData, String>),
    ArchiveLoaded(u64, Result<crate::archive::ArchiveListing, String>),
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
}

impl Tab {
    pub fn path(&self) -> Option<&Path> {
        self.pane.current().or(self.pending.as_deref())
    }

    pub fn title(&self) -> String {
        match self.path() {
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
}

pub struct App {
    pub(crate) ctx: egui::Context,
    pub(crate) sides: [Side; 2],
    pub(crate) split: bool,
    /// Left pane's share of the width in dual-pane mode.
    split_ratio: f32,
    pub(crate) active: usize,
    pub(crate) places: Option<Places>,
    pub(crate) favorites: Vec<PathBuf>,
    pub(crate) recent: Vec<PathBuf>,
    pub(crate) show_hidden: bool,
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
    pub(crate) search: crate::search_ui::SearchState,
    pub(crate) preview: crate::preview_ui::PreviewState,
    pub(crate) archive: crate::archive_ui::ArchiveState,
}

impl App {
    /// `open` is a folder from the command line; it's added as a tab on top of the restored session.
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>, home: PathBuf) -> Self {
        let ctx = cc.egui_ctx.clone();
        crate::keyhook::install(cc, &ctx);
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        crate::design::install(&ctx);
        let (tx, rx) = mpsc::channel();
        let saved = Session::load();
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
            }),
            address: None,
            focus_address: false,
            focus_filter: false,
            filter_had_focus: false,
            rect: Rect::NOTHING,
            rename: None,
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
            favorites: saved.favorites.clone(),
            recent: saved.recent.clone(),
            show_hidden: saved.show_hidden,
            notice: None,
            palette: None,
            fonts: crate::fonts::Fonts::install(&ctx),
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
            search: crate::search_ui::SearchState::default(),
            preview: crate::preview_ui::PreviewState::default(),
            archive: crate::archive_ui::ArchiveState::default(),
            ctx,
        };
        let restore_errors: Vec<_> = [app.restore_linux_mounts(), app.restore_saved_searches()]
            .into_iter()
            .filter_map(Result::err)
            .collect();
        if !restore_errors.is_empty() {
            app.notify(restore_errors.join("\n"));
        }
        let fresh = saved.sides.is_empty();
        for i in 0..2 {
            let state = saved.sides.get(i).cloned().unwrap_or_default();
            let tabs: Vec<Tab> = state
                .tabs
                .into_iter()
                .map(|p| app.make_tab(p, true))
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
        app.load_storage();
        app
    }

    pub(crate) fn make_tab(&mut self, path: PathBuf, lazy: bool) -> Tab {
        let c = self.ctx.clone();
        let mut pane = Pane::new(move || c.request_repaint());
        pane.set_show_hidden(self.show_hidden);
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
        }
    }

    // ---- accessors ------------------------------------------------------------

    pub(crate) fn pane(&self, side: usize) -> &Pane {
        &self.sides[side].tabs.active().pane
    }

    pub(crate) fn pane_mut(&mut self, side: usize) -> &mut Pane {
        &mut self.sides[side].tabs.active_mut().pane
    }

    pub(crate) fn current(&self, side: usize) -> Option<PathBuf> {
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
        self.pane_mut(side).navigate(path);
    }

    /// Opens `path` in a new tab next to the active one.
    pub(crate) fn open_tab(&mut self, side: usize, path: PathBuf, activate: bool) {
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
                self.navigate(side, p);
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

    pub(crate) fn is_favorite(&self, path: Option<&Path>) -> bool {
        path.is_some_and(|p| self.favorites.iter().any(|f| f == p))
    }

    pub(crate) fn toggle_favorite(&mut self, path: PathBuf) {
        if let Some(i) = self.favorites.iter().position(|f| *f == path) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(path);
        }
    }

    pub(crate) fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        for side in &mut self.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.set_show_hidden(show);
            }
        }
    }

    pub(crate) fn begin_address_edit(&mut self, side: usize) {
        let text = self
            .current(side)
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
            Cmd::Refresh => self.pane_mut(s).refresh(),
            Cmd::EditAddress => self.begin_address_edit(s),
            Cmd::Filter => self.sides[s].focus_filter = true,
            Cmd::ToggleHidden => self.set_show_hidden(!self.show_hidden),
            Cmd::NewTab => {
                let p = self.current(s).or_else(dirs::home_dir);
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
                if let Some(p) = self.current(s) {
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
                    self.toggle_favorite(p);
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
                    self.notify("Select a ZIP archive to browse.");
                }
            }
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
            Cmd::Trash => self.trash_selected(s, false),
            Cmd::DeletePermanently => self.trash_selected(s, true),
            Cmd::Rename => self.begin_rename(s),
            Cmd::NewFolder => self.new_folder(s),
            Cmd::Undo => self.undo_last(),
            Cmd::Duplicate => self.duplicate(s),
            Cmd::CopyToOther => self.send_to_other_side(s, myproject_ops::plan::Kind::Copy),
            Cmd::MoveToOther => self.send_to_other_side(s, myproject_ops::plan::Kind::Move),
            Cmd::RescanDrives => self.rescan_devices(),
        }
    }

    // ---- per-frame work ---------------------------------------------------------

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Places(p) => self.places = Some(p),
                Msg::Notice(n) => self.notify(n),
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
                Msg::WslDistros(result) => self.wsl_distros_loaded(result),
                Msg::LinuxMounted(disk, partition, distro, result) => {
                    self.linux_mounted(disk, partition, distro, result)
                }
                Msg::LinuxUnmounted(disk, partition, distro, result) => {
                    self.linux_unmounted(disk, partition, distro, result)
                }
                Msg::SearchCompleted(report) => self.search_completed(*report),
                Msg::PreviewCompleted(id, result) => self.preview_completed(id, result),
                Msg::ArchiveLoaded(id, result) => self.archive_loaded(id, result),
            }
        }
    }

    /// Polls listings, starts lazy tabs, follows folder changes, and records recent folders.
    fn update_tabs(&mut self) {
        let ctx = self.ctx.clone();
        let visible = self.visible_sides();
        for (si, side) in self.sides.iter_mut().enumerate() {
            let active = side.tabs.active_index();
            for (ti, tab) in side.tabs.iter_mut().enumerate() {
                let shown = visible.contains(&si) && ti == active;
                if shown && let Some(p) = tab.pending.take() {
                    tab.pane.navigate(p);
                }
                tab.pane.poll();
                if tab.pending.is_none() {
                    tab.watch.follow(tab.pane.current(), &ctx);
                }
                // Hidden tabs keep the change flag and refresh once they're shown again.
                if shown
                    && !matches!(tab.pane.state(), LoadState::Loading)
                    && tab.watch.take_due(&ctx)
                {
                    tab.pane.refresh();
                }
                let cur = tab.pane.current();
                if cur.is_some() && cur != tab.seen.as_deref() {
                    let cur = cur.map(Path::to_path_buf);
                    if matches!(tab.pane.state(), LoadState::Ready { .. })
                        && let Some(p) = &cur
                    {
                        session::push_recent(&mut self.recent, p);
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
        ctx.input_mut(|i| {
            for info in COMMANDS {
                if (info.global || !typing) && info.keys.iter().any(|k| i.consume_shortcut(k)) {
                    fired.push(info.cmd);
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
                if i.consume_key(Modifiers::COMMAND, key) {
                    tab_index = Some(n);
                }
            }
        });
        for cmd in fired {
            self.run(cmd);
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
        let rows = if height.is_finite() {
            (height / ROW_HEIGHT) as isize
        } else {
            0
        };
        let page = rows.saturating_sub(6).max(1);
        let mut activate = false;
        let mut text = String::new();
        let p = &mut self.sides[s].tabs.active_mut().pane;
        ctx.input_mut(|i| {
            let m = i.modifiers;
            let (shift, ctrl) = (m.shift, m.command);
            if i.key_pressed(Key::ArrowDown) {
                p.move_cursor(1, shift, ctrl);
            } else if i.key_pressed(Key::ArrowUp) {
                p.move_cursor(-1, shift, ctrl);
            } else if i.key_pressed(Key::PageDown) {
                p.move_cursor(page, shift, ctrl);
            } else if i.key_pressed(Key::PageUp) {
                p.move_cursor(-page, shift, ctrl);
            } else if i.key_pressed(Key::Home) && !p.is_empty() {
                p.cursor_to(0, shift, ctrl);
            } else if i.key_pressed(Key::End) && !p.is_empty() {
                p.cursor_to(p.len() - 1, shift, ctrl);
            } else if i.consume_key(Modifiers::COMMAND, Key::A) {
                p.select_all();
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

    fn update_title(&mut self, ctx: &egui::Context) {
        let tab = self.sides[self.active].tabs.active();
        let title = match tab.path() {
            Some(_) => format!("{} — myProject", tab.title()),
            None => "myProject".to_owned(),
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
                })
                .collect(),
            split: self.split,
            split_ratio: self.split_ratio,
            active_side: self.active,
            favorites: self.favorites.clone(),
            recent: self.recent.clone(),
            show_hidden: self.show_hidden,
        }
    }

    fn save_session(&mut self, force: bool) {
        if !force && self.last_save.elapsed() < SAVE_INTERVAL {
            return;
        }
        self.last_save = Instant::now();
        let json = self.session().to_json();
        if json == self.saved_json {
            return;
        }
        match Session::save_json(&json) {
            Ok(()) => self.saved_json = json,
            Err(e) if !self.save_error_shown => {
                self.save_error_shown = true;
                self.notify(format!("Couldn't save tabs and favorites: {e}"));
            }
            Err(_) => {}
        }
    }
    /// Two sides with a draggable splitter between them (double-click resets to half).
    fn split_layout(&mut self, ui: &mut Ui) {
        const GAP: f32 = 8.0;
        let full = ui.available_rect_before_wrap();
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
        let stroke = if resp.hovered() || resp.dragged() {
            ui.visuals().widgets.hovered.fg_stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().vline(x, full.y_range(), stroke);
        let rects = [
            Rect::from_x_y_ranges(full.left()..=x - GAP / 2.0, full.y_range()),
            Rect::from_x_y_ranges(x + GAP / 2.0..=full.right(), full.y_range()),
        ];
        for (s, r) in rects.into_iter().enumerate() {
            let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt(("side-ui", s)));
            child.set_clip_rect(r.intersect(ui.clip_rect()));
            self.side(&mut child, s);
        }
        ui.allocate_rect(full, Sense::hover());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(s) = &mut self.snapshot {
            s.inject(&ctx);
        }
        self.drain_messages();
        self.update_tabs();
        self.activate_side_under_pointer(&ctx);
        self.check_close(&ctx);
        self.handle_drops(&ctx);
        self.watch_devices(&ctx);
        self.pump_queue();
        if self.ops.modal_open() {
            // Dialogs own the keyboard.
        } else if self.palette.is_some() {
            self.palette_keys(&ctx);
        } else {
            self.handle_keys(&ctx);
        }
        self.update_title(&ctx);

        Panel::left("places")
            .resizable(true)
            .default_size(230.0)
            .max_size(360.0)
            .show(ui, |ui| self.sidebar(ui));
        if self.ops.active().next().is_some() {
            Panel::bottom("transfers").show(ui, |ui| self.transfers_panel(ui));
        }
        CentralPanel::default().show(ui, |ui| {
            if self.split {
                self.split_layout(ui);
            } else {
                self.side(ui, 0);
            }
        });
        self.storage_window(&ctx);
        self.search_window(&ctx);
        self.preview_window(&ctx);
        self.archive_window(&ctx);
        self.palette_window(&ctx);
        self.ops_dialogs(&ctx);
        self.toast(&ctx);
        self.drop_overlay(&ctx);

        let loading = self
            .visible_sides()
            .any(|s| matches!(self.pane(s).state(), LoadState::Loading));
        if loading {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        self.save_session(false);
        if let Some(s) = &mut self.snapshot {
            s.tick(&ctx);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::keyhook::inject(ctx, raw);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
    }
}
