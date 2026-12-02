use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant, SystemTime},
};

use eframe::egui::{
    self, Align, Button, CentralPanel, Event, Key, Label, Layout, Modifiers, Panel, PointerButton,
    ProgressBar, RichText, ScrollArea, Sense, TextEdit, Ui, ViewportCommand,
};
use egui_extras::{Column, TableBuilder};
use myproject_core::{
    format::format_size,
    pane::{LoadState, Pane},
    path::{breadcrumbs, display_path, resolve_input},
    sort::SortKey,
};

use crate::win::{self, DriveInfo};

const ROW_HEIGHT: f32 = 22.0;
const NOTICE_TIME: Duration = Duration::from_secs(6);
const MAX_OPEN_AT_ONCE: usize = 32;

struct Places {
    quick: Vec<(&'static str, PathBuf)>,
    drives: Vec<DriveInfo>,
    wsl: Vec<PathBuf>,
}

enum Msg {
    Places(Places),
    Notice(String),
}

enum RowAction {
    Click { pos: usize, ctrl: bool, shift: bool },
    Activate(usize),
    Secondary(usize),
}

#[derive(Clone, Copy)]
enum MenuCmd {
    Open,
    CopyPath,
    CopyName,
    Reveal,
}

pub struct App {
    ctx: egui::Context,
    pane: Pane,
    places: Option<Places>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// `Some` while the address bar is in text-edit mode.
    address: Option<String>,
    focus_address: bool,
    focus_filter: bool,
    notice: Option<(String, Instant)>,
    type_ahead: (String, Instant),
    title: String,
    snapshot: Option<crate::snapshot::Snapshot>,
    fonts: crate::fonts::Fonts,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: PathBuf) -> Self {
        let ctx = cc.egui_ctx.clone();
        ctx.global_style_mut(|s| s.interaction.selectable_labels = false);
        let wake_ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            pane: Pane::new(move || wake_ctx.request_repaint()),
            places: None,
            tx,
            rx,
            address: None,
            focus_address: false,
            focus_filter: false,
            notice: None,
            type_ahead: (String::new(), Instant::now()),
            title: String::new(),
            snapshot: crate::snapshot::Snapshot::from_env(),
            fonts: crate::fonts::Fonts::install(&ctx),
            ctx,
        };
        app.pane.navigate(start);
        app.load_places();
        app
    }

    fn load_places(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let quick = [
                ("🏠 Home", dirs::home_dir()),
                ("🖥 Desktop", dirs::desktop_dir()),
                ("📄 Documents", dirs::document_dir()),
                ("⬇ Downloads", dirs::download_dir()),
                ("🖼 Pictures", dirs::picture_dir()),
                ("🎵 Music", dirs::audio_dir()),
                ("🎞 Videos", dirs::video_dir()),
            ]
            .into_iter()
            .filter_map(|(l, p)| p.map(|p| (l, p)))
            .collect();
            let places = Places {
                quick,
                drives: win::drives(),
                wsl: win::wsl_distros(),
            };
            if tx.send(Msg::Places(places)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Places(p) => self.places = Some(p),
                Msg::Notice(n) => self.notify(n),
            }
        }
    }

    fn navigate(&mut self, path: PathBuf) {
        self.address = None;
        self.pane.navigate(path);
    }

    /// Enter / double-click: open the folder under the cursor, or open the selected files.
    fn activate(&mut self) {
        if let Some(e) = self.pane.cursor_entry()
            && e.is_dir
        {
            let p = e.path.clone();
            self.navigate(p);
            return;
        }
        let files: Vec<PathBuf> = self
            .pane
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

    fn open_files(&self, files: Vec<PathBuf>) {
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

    fn run_menu(&mut self, cmd: MenuCmd) {
        let selected: Vec<_> = self
            .pane
            .selected_entries()
            .map(|e| (e.path.clone(), e.display_name.clone()))
            .collect();
        match cmd {
            MenuCmd::Open => self.activate(),
            MenuCmd::CopyPath => {
                let text: Vec<_> = selected.iter().map(|(p, _)| display_path(p)).collect();
                self.ctx.copy_text(text.join("\r\n"));
            }
            MenuCmd::CopyName => {
                let text: Vec<_> = selected.iter().map(|(_, n)| n.clone()).collect();
                self.ctx.copy_text(text.join("\r\n"));
            }
            MenuCmd::Reveal => {
                if let Some((p, _)) = selected.first()
                    && let Err(e) = win::reveal_in_explorer(p)
                {
                    self.notify(format!("Couldn't start Explorer: {e}"));
                }
            }
        }
    }

    fn submit_address(&mut self, text: &str) {
        match resolve_input(text, self.pane.current()) {
            Ok(p) => self.navigate(p),
            Err(e) => self.notify(e),
        }
    }

    // ---- keyboard -----------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let mut nav: Option<fn(&mut Self)> = None;
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::ALT, Key::ArrowLeft)
                || i.pointer.button_pressed(PointerButton::Extra1)
            {
                nav = Some(|s| s.pane.back(1));
            } else if i.consume_key(Modifiers::ALT, Key::ArrowRight)
                || i.pointer.button_pressed(PointerButton::Extra2)
            {
                nav = Some(|s| s.pane.forward(1));
            } else if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                nav = Some(|s| s.pane.up());
            } else if i.consume_key(Modifiers::NONE, Key::F5)
                || i.consume_key(Modifiers::COMMAND, Key::R)
            {
                nav = Some(|s| s.pane.refresh());
            } else if i.consume_key(Modifiers::COMMAND, Key::L)
                || i.consume_key(Modifiers::ALT, Key::D)
            {
                nav = Some(|s| s.begin_address_edit());
            } else if i.consume_key(Modifiers::COMMAND, Key::F) {
                nav = Some(|s| s.focus_filter = true);
            } else if i.consume_key(Modifiers::COMMAND, Key::H) {
                nav = Some(|s| s.pane.set_show_hidden(!s.pane.show_hidden()));
            }
        });
        if let Some(f) = nav {
            f(self);
            return;
        }
        if typing {
            return;
        }

        let page = ((ctx.content_rect().height() / ROW_HEIGHT) as isize - 4).max(1);
        let mut activate = false;
        let mut text = String::new();
        ctx.input_mut(|i| {
            let m = i.modifiers;
            let (shift, ctrl) = (m.shift, m.command);
            let p = &mut self.pane;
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
            for e in &i.events {
                if let Event::Text(t) = e {
                    text.push_str(t);
                }
            }
        });
        if activate {
            self.activate();
        }
        if !text.is_empty() && !(self.type_ahead.0.is_empty() && text.trim().is_empty()) {
            if self.type_ahead.1.elapsed() > Duration::from_millis(900) {
                self.type_ahead.0.clear();
            }
            self.type_ahead.0.push_str(&text.to_lowercase());
            self.type_ahead.1 = Instant::now();
            let prefix = self.type_ahead.0.clone();
            self.pane.select_by_prefix(&prefix);
        }
    }

    fn begin_address_edit(&mut self) {
        self.address = Some(self.pane.current().map(display_path).unwrap_or_default());
        self.focus_address = true;
    }

    // ---- panels -------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let h = self.pane.history();
            let mut jump_back = None;
            let mut jump_fwd = None;
            let back = ui
                .add_enabled(h.can_go_back(), Button::new("⬅"))
                .on_hover_text("Back (Alt+←). Right-click for history");
            back.context_menu(|ui| {
                for (i, p) in h.back_entries().enumerate().take(20) {
                    if ui.button(display_path(p)).clicked() {
                        jump_back = Some(i + 1);
                    }
                }
            });
            let fwd = ui
                .add_enabled(h.can_go_forward(), Button::new("➡"))
                .on_hover_text("Forward (Alt+→). Right-click for history");
            fwd.context_menu(|ui| {
                for (i, p) in h.forward_entries().enumerate().take(20) {
                    if ui.button(display_path(p)).clicked() {
                        jump_fwd = Some(i + 1);
                    }
                }
            });
            let up = ui
                .add_enabled(self.pane.can_go_up(), Button::new("⬆"))
                .on_hover_text("Up (Alt+↑)");
            let refresh = ui.button("⟳").on_hover_text("Refresh (F5)");
            if back.clicked() {
                self.pane.back(1);
            } else if let Some(n) = jump_back {
                self.pane.back(n);
            } else if fwd.clicked() {
                self.pane.forward(1);
            } else if let Some(n) = jump_fwd {
                self.pane.forward(n);
            } else if up.clicked() {
                self.pane.up();
            } else if refresh.clicked() {
                self.pane.refresh();
            }

            let filter_width = 220.0;
            let address_width =
                (ui.available_width() - filter_width - ui.spacing().item_spacing.x * 2.0)
                    .max(100.0);
            self.address_bar(ui, address_width);

            let mut filter = self.pane.filter().to_owned();
            let resp = ui.add(
                TextEdit::singleline(&mut filter)
                    .id_salt("filter")
                    .hint_text("🔍 Filter (Ctrl+F), *.txt")
                    .desired_width(filter_width),
            );
            if std::mem::take(&mut self.focus_filter) {
                resp.request_focus();
            }
            if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                filter.clear();
            }
            if resp.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Enter))
                && self.pane.cursor_pos().is_none()
                && !self.pane.is_empty()
            {
                self.pane.cursor_to(0, false, false);
            }
            self.pane.set_filter(filter);
        });
        ui.add_space(4.0);
    }

    fn address_bar(&mut self, ui: &mut Ui, width: f32) {
        let height = ui.spacing().interact_size.y;
        if let Some(text) = &mut self.address {
            let resp = ui.add(
                TextEdit::singleline(text)
                    .id_salt("address")
                    .desired_width(width),
            );
            if std::mem::take(&mut self.focus_address) {
                resp.request_focus();
            }
            if resp.lost_focus() {
                let text = self.address.take().unwrap_or_default();
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    self.submit_address(&text);
                }
            }
            return;
        }
        let crumbs = self.pane.current().map(breadcrumbs).unwrap_or_default();
        let mut target = None;
        let mut edit = false;
        let (rect, bg) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
        ui.painter()
            .rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(4.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        child.set_clip_rect(rect);
        // Laid out right-to-left so the deepest folders stay visible when the path is long.
        for (i, (label, path)) in crumbs.iter().enumerate().rev() {
            if child
                .add(Button::new(label).frame(false))
                .on_hover_text(display_path(path))
                .clicked()
            {
                target = Some(path.clone());
            }
            if i > 0 {
                child.label(RichText::new("›").weak());
            }
        }
        if bg.clicked() {
            edit = true;
        }
        bg.on_hover_text("Click to type a path (Ctrl+L)");
        if let Some(t) = target {
            self.navigate(t);
        } else if edit {
            self.begin_address_edit();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let current = self.pane.current().map(Path::to_path_buf);
        let mut target = None;
        let mut reload = false;
        ScrollArea::vertical().show(ui, |ui| {
            let Some(places) = &self.places else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading locations…");
                });
                return;
            };
            ui.add_space(4.0);
            ui.label(RichText::new("Quick access").strong());
            for (label, path) in &places.quick {
                if ui
                    .selectable_label(current.as_ref() == Some(path), *label)
                    .clicked()
                {
                    target = Some(path.clone());
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Drives").strong());
                if ui
                    .small_button("⟳")
                    .on_hover_text("Rescan drives")
                    .clicked()
                {
                    reload = true;
                }
            });
            for d in &places.drives {
                let resp = ui.selectable_label(
                    current.as_ref() == Some(&d.root),
                    format!("💾 {}", d.title()),
                );
                let tip = if d.filesystem.is_empty() {
                    "Not ready or unrecognized filesystem".to_owned()
                } else {
                    d.filesystem.clone()
                };
                if resp.on_hover_text(tip).clicked() {
                    target = Some(d.root.clone());
                }
                if let Some((free, total)) = d.space.filter(|s| s.1 > 0) {
                    let used = 1.0 - free as f32 / total as f32;
                    ui.add(
                        ProgressBar::new(used)
                            .desired_height(6.0)
                            .fill(if used > 0.9 {
                                egui::Color32::from_rgb(200, 60, 60)
                            } else {
                                ui.visuals().selection.bg_fill
                            }),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} free of {}",
                            format_size(free),
                            format_size(total)
                        ))
                        .small()
                        .weak(),
                    );
                }
            }
            if !places.wsl.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Linux (WSL)").strong());
                for p in &places.wsl {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if ui
                        .selectable_label(current.as_ref() == Some(p), format!("🐧 {name}"))
                        .clicked()
                    {
                        target = Some(p.clone());
                    }
                }
            }
        });
        if reload {
            self.places = None;
            self.load_places();
        }
        if let Some(t) = target {
            self.navigate(t);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (n, total) = (self.pane.len(), self.pane.total());
            if self.pane.filter().is_empty() {
                ui.label(format!("{n} items"));
                if total > n {
                    ui.label(
                        RichText::new(format!("({} hidden — Ctrl+H to show)", total - n)).weak(),
                    );
                }
            } else {
                ui.label(format!("{n} of {total} items match"));
            }
            let (sel, bytes) = self.pane.selection_summary();
            if sel > 0 {
                ui.separator();
                ui.label(if bytes > 0 {
                    format!("{sel} selected, {}", format_size(bytes))
                } else {
                    format!("{sel} selected")
                });
            }
            match self.pane.state() {
                LoadState::Loading => {
                    ui.separator();
                    ui.spinner();
                    ui.label(format!("Loading… {total}"));
                }
                LoadState::Ready { elapsed, skipped } => {
                    ui.separator();
                    ui.label(RichText::new(format!("Listed in {} ms", elapsed.as_millis())).weak());
                    if *skipped > 0 {
                        ui.label(
                            RichText::new(format!("⚠ {skipped} items couldn't be read"))
                                .color(ui.visuals().warn_fg_color),
                        );
                    }
                }
                _ => {}
            }
            if let Some((text, at)) = &self.notice {
                if at.elapsed() < NOTICE_TIME {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(text).color(ui.visuals().warn_fg_color));
                    });
                    ui.ctx().request_repaint_after(NOTICE_TIME);
                } else {
                    self.notice = None;
                }
            }
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        if let LoadState::Failed(err) = self.pane.state() {
            let err = err.clone();
            let mut action = None;
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label(RichText::new("⚠").size(40.0));
                ui.label(RichText::new(err.summary()).heading());
                ui.label(RichText::new(display_path(&err.path)).monospace());
                ui.label(RichText::new(&err.detail).weak());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 260.0).max(0.0) / 2.0);
                    if ui.button("Retry").clicked() {
                        action = Some(0);
                    }
                    if ui
                        .add_enabled(self.pane.history().can_go_back(), Button::new("Go back"))
                        .clicked()
                    {
                        action = Some(1);
                    }
                    if err.kind == myproject_core::error::FsErrorKind::NotADirectory
                        && ui.button("Open file").clicked()
                    {
                        action = Some(2);
                    }
                });
            });
            match action {
                Some(0) => self.pane.refresh(),
                Some(1) => self.pane.back(1),
                Some(2) => self.open_files(vec![err.path.clone()]),
                _ => {}
            }
            return;
        }

        let loading = matches!(self.pane.state(), LoadState::Loading);
        if self.pane.is_empty() {
            ui.centered_and_justified(|ui| {
                if loading {
                    ui.spinner();
                } else if !self.pane.filter().is_empty() {
                    ui.label(
                        RichText::new(format!("No items match \"{}\".", self.pane.filter())).weak(),
                    );
                } else if self.pane.total() > 0 {
                    ui.label(
                        RichText::new("Only hidden items here. Press Ctrl+H to show them.").weak(),
                    );
                } else {
                    ui.label(RichText::new("This folder is empty.").weak());
                }
            });
            return;
        }
        self.table(ui);
    }

    fn table(&mut self, ui: &mut Ui) {
        let scroll_to = self.pane.take_scroll_request();
        let sort = self.pane.sort();
        let mut new_sort = None;
        let mut action = None;
        let mut menu = None;
        let mut non_ascii = String::new();
        let pane = &self.pane;

        let mut tb = TableBuilder::new(ui)
            .striped(true)
            .sense(Sense::click())
            .auto_shrink(false)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(
                Column::initial(380.0)
                    .at_least(120.0)
                    .clip(true)
                    .resizable(true),
            )
            .column(
                Column::initial(150.0)
                    .at_least(80.0)
                    .clip(true)
                    .resizable(true),
            )
            .column(
                Column::initial(130.0)
                    .at_least(60.0)
                    .clip(true)
                    .resizable(true),
            )
            .column(Column::remainder().at_least(80.0));
        if let Some(p) = scroll_to {
            tb = tb.scroll_to_row(p, None);
        }
        tb.header(24.0, |mut h| {
            for (label, key) in [
                ("Name", SortKey::Name),
                ("Date modified", SortKey::Modified),
                ("Type", SortKey::Type),
                ("Size", SortKey::Size),
            ] {
                h.col(|ui| {
                    let arrow = match (sort.key == key, sort.ascending) {
                        (true, true) => " ▲",
                        (true, false) => " ▼",
                        _ => "",
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(format!("{label}{arrow}")).strong())
                                .frame(false),
                        )
                        .clicked()
                    {
                        new_sort = Some(sort.toggled(key));
                    }
                });
            }
        })
        .body(|body| {
            body.rows(ROW_HEIGHT, pane.len(), |mut row| {
                let pos = row.index();
                let e = pane.entry(pos);
                if !e.display_name.is_ascii() {
                    non_ascii.push_str(&e.display_name);
                }
                row.set_selected(pane.is_selected(pos));
                let weak = e.hidden || e.system;
                let style = |t: String| {
                    if weak {
                        RichText::new(t).weak()
                    } else {
                        RichText::new(t)
                    }
                };
                row.col(|ui| {
                    let icon = if e.is_dir { "📁" } else { "📄" };
                    let link = if e.is_link { " ↗" } else { "" };
                    let focus = if pane.cursor_pos() == Some(pos) {
                        "▸"
                    } else {
                        " "
                    };
                    ui.add(
                        Label::new(style(format!("{focus}{icon} {}{link}", e.display_name)))
                            .truncate(),
                    );
                });
                row.col(|ui| {
                    ui.label(style(e.modified.map(format_time).unwrap_or_default()));
                });
                row.col(|ui| {
                    ui.add(Label::new(style(e.type_label())).truncate());
                });
                row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(style(e.size.map(format_size).unwrap_or_default()));
                    });
                });
                let r = row.response();
                if r.double_clicked() {
                    action = Some(RowAction::Activate(pos));
                } else if r.clicked() {
                    let m = r.ctx.input(|i| i.modifiers);
                    action = Some(RowAction::Click {
                        pos,
                        ctrl: m.command,
                        shift: m.shift,
                    });
                } else if r.secondary_clicked() {
                    action = Some(RowAction::Secondary(pos));
                }
                r.context_menu(|ui| {
                    for (label, cmd) in [
                        ("Open", MenuCmd::Open),
                        ("Copy path", MenuCmd::CopyPath),
                        ("Copy name", MenuCmd::CopyName),
                        ("Show in Windows Explorer", MenuCmd::Reveal),
                    ] {
                        if ui.button(label).clicked() {
                            menu = Some(cmd);
                        }
                    }
                });
            });
        });

        if let Some(s) = new_sort {
            self.pane.set_sort(s);
        }
        if !non_ascii.is_empty() {
            self.fonts.ensure(&self.ctx, &non_ascii);
        }
        match action {
            Some(RowAction::Click { pos, ctrl, shift }) => self.pane.click(pos, ctrl, shift),
            Some(RowAction::Activate(pos)) => {
                self.pane.click(pos, false, false);
                self.activate();
            }
            Some(RowAction::Secondary(pos)) => self.pane.ensure_selected(pos),
            None => {}
        }
        if let Some(cmd) = menu {
            self.run_menu(cmd);
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match self.pane.current() {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| display_path(p));
                format!("{name} — myProject")
            }
            None => "myProject".to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

fn format_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_messages();
        self.pane.poll();
        self.handle_keys(&ctx);
        self.update_title(&ctx);

        Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        Panel::left("places")
            .resizable(true)
            .default_size(230.0)
            .show(ui, |ui| self.sidebar(ui));
        CentralPanel::default().show(ui, |ui| self.content(ui));

        if matches!(self.pane.state(), LoadState::Loading) {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        if let Some(s) = &mut self.snapshot {
            s.tick(&ctx);
        }
    }
}
