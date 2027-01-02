//! The embedded terminal panel: a real console (ConPTY via `portable-pty`) rendered from a
//! `vt100` screen. It holds several sessions as tabs, each running a shell of the user's choice
//! (PowerShell 7 when installed, else Windows PowerShell, by default). The active tab follows
//! the folder you browse when it's sitting at a prompt, and supports selection, copy (Ctrl+C
//! with a selection), paste (Ctrl+V or right-click) and scrollback.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{
    Color32, CornerRadius, Event, EventFilter, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    Ui, Vec2,
};

use crate::app::App;
use crate::services::tasks::{LatestQuery, Wake};
use crate::services::terminal::{Parser, Probe, Session, Shell, location_command, wsl_shells};
use crate::theme::{self, Theme, glyph};

const FONT_SIZE: f32 = 13.0;
const HEADER_H: f32 = 30.0;

pub(crate) struct Term {
    session: Session,
    parser: Arc<Mutex<Parser>>,
    size: (u16, u16),
    /// The folder the shell was last sent to.
    synced: Option<PathBuf>,
    /// Text selection as (row, col) in screen cells: anchor and current end.
    sel: Option<((u16, u16), (u16, u16))>,
    /// The shell asked for; `None` is the default shell.
    requested: Option<Shell>,
    /// Start this tab's shell again once the current one has stopped.
    restart: bool,
}

impl Term {
    pub fn spawn(
        shell: Option<Shell>,
        cwd: &Path,
        rows: u16,
        cols: u16,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let session = Session::spawn(
            shell.clone(),
            cwd,
            rows,
            cols,
            &crate::ui::repaint::wake(ctx),
        )?;
        let parser = session.parser.clone();
        Ok(Self {
            session,
            parser,
            size: (rows, cols),
            synced: Some(cwd.to_path_buf()),
            sel: None,
            requested: shell,
            restart: false,
        })
    }

    /// The short shell name on the tab.
    fn name(&self) -> &str {
        self.session
            .shell
            .as_ref()
            .or(self.requested.as_ref())
            .map_or("Terminal", Shell::short)
    }

    pub fn exited(&self) -> bool {
        self.session.exited()
    }

    pub fn send(&self, bytes: &[u8]) {
        if let Err(error) = self.session.send(bytes) {
            self.session.report(error);
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if self.size == (rows, cols) {
            return;
        }
        if !self.session.stopping()
            && let Err(error) = self.session.resize(rows, cols)
        {
            self.session.report(error);
            return;
        }
        self.size = (rows, cols);
        match self.parser.lock() {
            Ok(mut parser) => parser.set_size(
                crate::services::terminal::nz(rows),
                crate::services::terminal::nz(cols),
            ),
            Err(_) => self
                .session
                .report("Terminal screen resize lock is poisoned."),
        }
    }

    pub fn title(&self) -> String {
        match self.parser.lock() {
            Ok(parser) => parser.callbacks().title.clone(),
            Err(_) => {
                self.session
                    .report("Terminal screen title lock is poisoned.");
                "Terminal screen unavailable".into()
            }
        }
    }

    /// Changes the shell's folder when it's idle at a prompt (nothing typed, no full-screen
    /// app); otherwise waits for a later frame. Returns a notice when the shell can't be sent
    /// to this folder; it isn't tried again for the same folder.
    fn follow(&mut self, want: &Path) -> Option<String> {
        if self.synced.as_deref() == Some(want) || self.exited() || self.session.stopping() {
            return None;
        }
        let shell = self.session.shell.clone()?;
        let at_prompt = match self.parser.lock() {
            Ok(p) => {
                let s = p.screen();
                if s.alternate_screen() || s.scrollback() > 0 {
                    false
                } else {
                    let (row, col) = s.cursor_position();
                    let cols = s.size().1.get();
                    let before = s.contents_between(row, 0, row, col);
                    let line = s.contents_between(row, 0, row, cols);
                    before.trim_end().chars().last().is_some_and(prompt_end)
                        && line.trim_end() == before.trim_end()
                }
            }
            Err(_) => {
                self.session
                    .report("Terminal follow-folder screen lock is poisoned.");
                return None;
            }
        };
        if !at_prompt {
            return None;
        }
        let command = match location_command(&shell, want) {
            Ok(command) => command,
            Err(refused) => {
                self.synced = Some(want.to_path_buf());
                return Some(refused);
            }
        };
        match self.session.send(command.as_bytes()) {
            Ok(()) => self.synced = Some(want.to_path_buf()),
            Err(error) => self.session.report(error),
        }
        None
    }

    fn paste(&self, text: &str) {
        let bracketed = match self.parser.lock() {
            Ok(parser) => parser.screen().bracketed_paste(),
            Err(_) => {
                self.session
                    .report("Terminal paste screen lock is poisoned.");
                return;
            }
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            self.send(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.send(text.as_bytes());
        }
    }

    fn scroll_to_bottom(&self) {
        match self.parser.lock() {
            Ok(mut parser) => parser.screen_mut().set_scrollback(0),
            Err(_) => self
                .session
                .report("Terminal scrollback screen lock is poisoned."),
        }
    }

    fn selected_text(&self) -> Result<Option<String>, String> {
        let Some((a, b)) = self.sel else {
            return Ok(None);
        };
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        let p = self
            .parser
            .lock()
            .map_err(|_| "Terminal selection screen lock is poisoned.".to_owned())?;
        let text = p.screen().contents_between(s.0, s.1, e.0, e.1 + 1);
        Ok((!text.is_empty()).then_some(text))
    }
}

/// The terminal panel's sessions, one per tab. Every session, shown or closing, stays owned
/// here until its shell, console and workers have stopped.
#[derive(Default)]
pub(crate) struct Terms {
    tabs: Vec<Term>,
    active: usize,
    /// Sessions whose tab was closed, kept until they have stopped.
    closing: Vec<Term>,
    /// A session to start at a tab position: `(index, shell)`.
    pending: Option<(usize, Option<Shell>)>,
    /// The installed shells, without WSL distributions, once detected.
    detected: Option<Vec<Shell>>,
    detect: LatestQuery<Vec<Shell>>,
    detecting: bool,
    /// The tab last scrolled into view in the tab strip.
    revealed: Option<usize>,
}

impl Terms {
    fn all(&self) -> impl Iterator<Item = &Term> {
        self.tabs.iter().chain(&self.closing)
    }

    fn all_mut(&mut self) -> impl Iterator<Item = &mut Term> {
        self.tabs.iter_mut().chain(&mut self.closing)
    }

    /// Closes tab `index`: the tab goes at once and its shell stops in the background.
    fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let mut term = self.tabs.remove(index);
        term.restart = false;
        term.session.request_close();
        self.closing.push(term);
        self.active = after_removal(self.active, index, self.tabs.len());
    }

    /// Starts shell detection once; it only checks files.
    fn detect_shells(&mut self, wake: &Wake) -> Result<(), String> {
        if self.detecting {
            return Ok(());
        }
        self.detecting = true;
        self.detect
            .request("terminal-shells", wake, |_| {
                Probe::from_env().detect(&|exe| exe.is_file())
            })
            .map_err(|error| format!("Couldn't look for installed shells: {error}"))
    }

    /// The installed shells with the WSL distributions from `wsl` (places), once detected.
    pub(crate) fn shells(&self, wsl: &[PathBuf]) -> Option<Vec<Shell>> {
        let mut shells = self.detected.clone()?;
        shells.extend(wsl_shells(wsl));
        Some(shells)
    }
}

/// The active tab after tab `removed` went, leaving `len` tabs.
fn after_removal(active: usize, removed: usize, len: usize) -> usize {
    if removed < active || active >= len {
        active.saturating_sub(1)
    } else {
        active
    }
}

/// The bytes a key press sends, as a VT terminal would.
fn key_bytes(key: Key, m: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = m.ctrl || m.command;
    let arrow = |c: char| -> Vec<u8> {
        if ctrl {
            format!("\x1b[1;5{c}").into_bytes()
        } else if m.shift {
            format!("\x1b[1;2{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| format!("\x1b[{n}~").into_bytes();
    Some(match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Backspace if ctrl => b"\x17".to_vec(),
        Key::Backspace => b"\x7f".to_vec(),
        Key::Escape => b"\x1b".to_vec(),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ if ctrl => {
            let name = key.name();
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => {
                    vec![(c.to_ascii_uppercase() as u8) & 0x1f]
                }
                _ => match key {
                    Key::Space => vec![0],
                    Key::OpenBracket => vec![0x1b],
                    Key::Backslash => vec![0x1c],
                    Key::CloseBracket => vec![0x1d],
                    _ => return None,
                },
            }
        }
        _ => return None,
    })
}

/// Windows Terminal's "Campbell" scheme for the 16 ANSI colors.
const ANSI: [u32; 16] = [
    0x0C0C0C, 0xC50F1F, 0x13A10E, 0xC19C00, 0x0037DA, 0x881798, 0x3A96DD, 0xCCCCCC, 0x767676,
    0xE74856, 0x16C60C, 0xF9F1A5, 0x3B78FF, 0xB4009E, 0x61D6D6, 0xF2F2F2,
];

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn color(c: vt100::Color, default: Color32, bold: bool) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) if i < 8 && bold => rgb(ANSI[i as usize + 8]),
        vt100::Color::Idx(i) if i < 16 => rgb(ANSI[i as usize]),
        vt100::Color::Idx(i) if i < 232 => {
            let i = i - 16;
            let l = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(l(i / 36), l((i / 6) % 6), l(i % 6))
        }
        vt100::Color::Idx(i) => {
            let g = 8 + (i - 232) * 10;
            Color32::from_rgb(g, g, g)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// What the panel header asked for.
enum HeaderAction {
    Select(usize),
    Close(usize),
    /// Open a new tab with this shell; `None` is the default shell.
    New(Option<Shell>),
    Restart,
    Hide,
    CloseAll,
}

impl App {
    pub(crate) fn terminal_busy(&self) -> bool {
        self.terminal_sessions() > 0
    }

    /// Shells still running or ending, for the quit dialog.
    pub(crate) fn terminal_sessions(&self) -> usize {
        self.features
            .terms
            .all()
            .filter(|term| term.session.is_busy())
            .count()
    }

    pub(crate) fn block_terminal(&mut self) {
        for term in self.features.terms.all_mut() {
            term.session.begin_shutdown();
        }
    }

    pub(crate) fn stop_terminal(&mut self) {
        self.features.terms.pending = None;
        for term in self.features.terms.all_mut() {
            term.restart = false;
            term.session.request_close();
        }
    }

    pub(crate) fn resume_terminal(&mut self) {
        for term in self.features.terms.all_mut() {
            term.session.keep_running();
        }
    }

    /// The installed shells, for the menu and Settings; starts detection the first time.
    pub(crate) fn terminal_shells(&mut self) -> Option<Vec<Shell>> {
        if let Err(error) = self
            .features
            .terms
            .detect_shells(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        let wsl = self
            .services
            .places
            .snapshot()
            .map_or(&[][..], |snapshot| snapshot.wsl.as_slice());
        self.features.terms.shells(wsl)
    }

    pub(crate) fn poll_terminal(&mut self) -> Vec<String> {
        let quitting = self.features.ops.quitting || self.features.ops.confirm_quit;
        let terms = &mut self.features.terms;
        let mut notices = Vec::new();
        let detection = terms.detect.poll();
        if let Some(error) = detection.retired_error {
            notices.push(format!("A retired shell search failed: {error}"));
        }
        match detection.value {
            Some(Ok(shells)) => terms.detected = Some(shells),
            Some(Err(error)) => {
                terms.detected = Some(Vec::new());
                notices.push(format!("Couldn't look for installed shells: {error}"));
            }
            None => {}
        }
        let (mut failed, mut reopen, mut emptied, mut restarted) = (false, false, false, false);
        let mut i = 0;
        while i < terms.tabs.len() {
            let term = &mut terms.tabs[i];
            let update = term.session.poll();
            notices.extend(update.notices);
            if update.failed {
                failed = true;
                if term.session.stopping() {
                    term.restart = false;
                    reopen = true;
                }
            } else if term.session.exit_code() == Some(0)
                && !term.session.stopping()
                && !term.restart
            {
                // `exit` or a normal end closes the tab; a failure code keeps it open to read.
                terms.close(i);
                emptied = terms.tabs.is_empty();
                continue;
            } else if term.session.removable() {
                let term = terms.tabs.remove(i);
                if term.restart && !self.features.ops.quitting {
                    terms.pending = Some((i, term.requested));
                    restarted = true;
                } else {
                    terms.active = after_removal(terms.active, i, terms.tabs.len());
                }
                continue;
            }
            i += 1;
        }
        let mut i = 0;
        while i < terms.closing.len() {
            let update = terms.closing[i].session.poll();
            notices.extend(update.notices);
            if update.failed {
                // A shell that didn't stop comes back as a tab, so its error can be read.
                failed = true;
                reopen = true;
                terms.tabs.push(terms.closing.remove(i));
                terms.active = terms.tabs.len() - 1;
            } else if terms.closing[i].session.removable() {
                terms.closing.remove(i);
            } else {
                i += 1;
            }
        }
        if failed && quitting {
            self.cancel_quit();
        }
        if reopen || restarted {
            self.features.term_open = true;
            self.features.term_focus_request |= restarted;
        } else if emptied {
            self.features.term_open = false;
            self.features.term_focused = false;
        }
        notices
    }

    pub(crate) fn toggle_terminal(&mut self) {
        if self.features.ops.quitting || self.features.ops.confirm_quit {
            self.notify("Choose Keep running before opening the terminal.");
            return;
        }
        self.features.term_open = !self.features.term_open;
        self.features.term_focus_request = self.features.term_open;
        if !self.features.term_open {
            self.features.term_focused = false;
        }
    }

    /// The active filesystem location; the native worker validates its working directory.
    fn term_folder(&self) -> Option<PathBuf> {
        self.current(self.navigation.active)
            .filter(|p| !lucis_rover_core::path::is_page(p))
    }

    /// The tab strip: returns what was clicked.
    fn terminal_header(&mut self, ui: &mut Ui, header: Rect, t: &Theme) -> Option<HeaderAction> {
        let mut action = None;
        theme::paint_glyph(
            ui,
            Pos2::new(header.left() + 18.0, header.center().y),
            glyph::TERMINAL,
            13.0,
            t.muted,
        );
        let font = FontId::proportional(t.small());
        // Right: close all, hide, restart; then "+" and the shell menu after the tabs.
        let mut bx = header.right() - 18.0;
        for (g, tip, a) in [
            (
                glyph::CLOSE,
                "Close all terminals (ends every shell)",
                HeaderAction::CloseAll,
            ),
            (
                glyph::CHEVRON_DOWN,
                "Hide panel (Ctrl+`)",
                HeaderAction::Hide,
            ),
            (glyph::REFRESH, "Restart shell", HeaderAction::Restart),
        ] {
            let r = Rect::from_center_size(Pos2::new(bx, header.center().y), Vec2::splat(24.0));
            let resp = ui
                .interact(r, ui.scope_id().with(("term-btn", tip)), Sense::click())
                .on_hover_text(tip);
            theme::hover_fill(ui, r, &resp, t, 4);
            theme::paint_glyph(ui, r.center(), g, 11.0, t.muted);
            if resp.clicked() {
                action = Some(a);
            }
            bx -= 28.0;
        }
        let tabs_right = bx - 2.0 * 28.0;
        let left = header.left() + 34.0;
        let names: Vec<(String, String)> = {
            let tabs = &self.features.terms.tabs;
            tabs.iter()
                .enumerate()
                .map(|(i, term)| {
                    let name = term.name();
                    let same = tabs.iter().filter(|other| other.name() == name).count();
                    let nth = tabs[..i]
                        .iter()
                        .filter(|other| other.name() == name)
                        .count();
                    let label = if same > 1 {
                        format!("{name} {}", nth + 1)
                    } else {
                        name.to_owned()
                    };
                    (label, term.title())
                })
                .collect()
        };
        // The tabs scroll sideways (mouse wheel) when they don't fit; + and the menu stay put.
        let strip = Rect::from_x_y_ranges(left..=tabs_right.max(left), header.y_range());
        let active_tab = self.features.terms.active;
        // Scroll the active tab into view until it's whole, close button included.
        let reveal = self.features.terms.revealed != Some(active_tab);
        let mut revealed = false;
        let mut strip_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(strip)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        strip_ui.style_mut().always_scroll_the_only_direction = true;
        let scrolled = egui::ScrollArea::horizontal()
            .id_salt("term-tabs")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut strip_ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (i, (label, title)) in names.iter().enumerate() {
                    let text_w = ui
                        .painter()
                        .layout_no_wrap(label.clone(), font.clone(), t.text)
                        .size()
                        .x;
                    let (r, resp) = ui.allocate_exact_size(
                        Vec2::new(text_w + 44.0, header.height() - 6.0),
                        Sense::click(),
                    );
                    let active = i == active_tab;
                    if active && reveal {
                        let clip = ui.clip_rect().x_range();
                        if clip.min <= r.left() && r.right() <= clip.max {
                            revealed = true;
                        } else {
                            resp.scroll_to_me(None);
                        }
                    }
                    crate::accessibility::set_node(
                        ui,
                        resp.id,
                        egui::accesskit::Role::Tab,
                        label,
                        Some(active),
                        None,
                    );
                    if active {
                        ui.painter()
                            .rect_filled(r, t.round(4.0, r.height()), t.selected);
                    } else {
                        theme::hover_fill(ui, r, &resp, t, 4);
                    }
                    let close = Rect::from_center_size(
                        Pos2::new(r.right() - 12.0, r.center().y),
                        Vec2::splat(18.0),
                    );
                    theme::paint_text(
                        ui,
                        Rect::from_x_y_ranges(r.left() + 10.0..=close.left() - 2.0, r.y_range()),
                        label,
                        font.clone(),
                        if active { t.text } else { t.muted },
                        false,
                    );
                    let tip = if title.is_empty() { label } else { title };
                    let resp = resp.on_hover_text(tip);
                    let close_resp = ui
                        .interact(
                            close,
                            ui.scope_id().with(("term-tab-close", i)),
                            Sense::click(),
                        )
                        .on_hover_text("Close terminal (ends its shell)");
                    if active || resp.hovered() || close_resp.hovered() {
                        theme::hover_fill(ui, close, &close_resp, t, 3);
                        theme::paint_glyph(ui, close.center(), glyph::CLOSE, 9.0, t.muted);
                    }
                    if close_resp.clicked() || resp.middle_clicked() {
                        action = Some(HeaderAction::Close(i));
                    } else if resp.clicked() {
                        action = Some(HeaderAction::Select(i));
                    }
                }
            });
        if revealed {
            self.features.terms.revealed = Some(active_tab);
        }
        // Tabs scrolled under the glyph end at a divider instead of running into it.
        if scrolled.state.clamped_offset().x > 0.0 {
            ui.painter().vline(
                left - 2.0,
                header.y_range().shrink(8.0),
                Stroke::new(1.0, t.line),
            );
        }
        let x = left + scrolled.content_size.x.min(strip.width());
        let add = Rect::from_center_size(Pos2::new(x + 14.0, header.center().y), Vec2::splat(24.0));
        let resp = ui
            .interact(add, ui.scope_id().with("term-new"), Sense::click())
            .on_hover_text("New terminal (default shell)");
        theme::hover_fill(ui, add, &resp, t, 4);
        theme::paint_glyph(ui, add.center(), glyph::ADD, 11.0, t.muted);
        if resp.clicked() {
            action = Some(HeaderAction::New(
                self.preferences.settings.default_shell.clone(),
            ));
        }
        let pick = add.translate(Vec2::new(26.0, 0.0));
        let resp = ui
            .interact(pick, ui.scope_id().with("term-shells"), Sense::click())
            .on_hover_text("New terminal with another shell");
        theme::hover_fill(ui, pick, &resp, t, 4);
        theme::paint_glyph(ui, pick.center(), glyph::CHEVRON_DOWN, 9.0, t.muted);
        let shells = self.terminal_shells();
        egui::Popup::menu(&resp)
            .width(220.0)
            .show(|ui| match &shells {
                None => {
                    ui.label(
                        egui::RichText::new("Looking for shells…")
                            .size(t.small())
                            .color(t.muted),
                    );
                }
                Some(shells) => {
                    for shell in shells {
                        if ui.button(shell.label()).clicked() {
                            action = Some(HeaderAction::New(Some(shell.clone())));
                        }
                    }
                }
            });
        action
    }

    pub(crate) fn terminal_panel(&mut self, ui: &mut Ui) {
        let terminal_input = self.terminal_keyboard_allowed();
        let t = Theme::get(ui.ctx());
        let full = ui.max_rect();
        ui.allocate_rect(full, Sense::hover());
        let header = Rect::from_min_size(full.min, Vec2::new(full.width(), HEADER_H));
        let body = Rect::from_min_max(
            Pos2::new(full.left() + 10.0, header.bottom()),
            Pos2::new(full.right() - 6.0, full.bottom() - 6.0),
        );
        let quitting = self.features.ops.quitting || self.features.ops.confirm_quit;
        let terms = &mut self.features.terms;
        if terms.tabs.is_empty() && terms.pending.is_none() {
            terms.pending = Some((0, self.preferences.settings.default_shell.clone()));
        }

        match self.terminal_header(ui, header, &t) {
            Some(HeaderAction::Restart | HeaderAction::New(_)) if quitting => {
                self.notify("Choose Keep running before starting a terminal.");
                return;
            }
            Some(HeaderAction::Restart) => {
                let terms = &mut self.features.terms;
                if let Some(term) = terms.tabs.get_mut(terms.active) {
                    term.restart = true;
                    term.session.request_close();
                }
                self.features.term_focus_request = true;
            }
            Some(HeaderAction::New(shell)) => {
                let terms = &mut self.features.terms;
                terms.pending = Some((terms.tabs.len(), shell));
                self.features.term_focus_request = true;
            }
            Some(HeaderAction::Select(i)) => {
                self.features.terms.active = i;
                self.features.term_focus_request = true;
            }
            Some(HeaderAction::Close(i)) => {
                self.features.terms.close(i);
                if self.features.terms.tabs.is_empty() {
                    self.features.terms.pending = None;
                    self.features.term_open = false;
                    self.features.term_focused = false;
                    return;
                }
                self.features.term_focus_request = true;
            }
            Some(HeaderAction::Hide) => {
                self.features.term_open = false;
                self.features.term_focused = false;
                return;
            }
            Some(HeaderAction::CloseAll) => {
                let terms = &mut self.features.terms;
                while !terms.tabs.is_empty() {
                    terms.close(terms.tabs.len() - 1);
                }
                terms.pending = None;
                self.features.term_open = false;
                self.features.term_focused = false;
                return;
            }
            None => {}
        }

        // Cell metrics.
        let font = FontId::monospace(FONT_SIZE);
        let m = ui
            .painter()
            .layout_no_wrap("M".into(), font.clone(), t.text);
        let (cw, ch) = (m.size().x.max(1.0), m.size().y.ceil().max(1.0));
        let cols = ((body.width() / cw).floor() as u16).max(10);
        let rows = ((body.height() / ch).floor() as u16).max(2);

        let want = self.term_folder();
        if let Some((index, shell)) = self.features.terms.pending.clone() {
            if quitting || ui.ctx().input(|input| input.viewport().close_requested()) {
                theme::paint_text(
                    ui,
                    body,
                    "Choose Keep running before starting a terminal.",
                    FontId::proportional(t.small()),
                    t.warn,
                    false,
                );
                return;
            }
            let cwd = want
                .clone()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("C:\\"));
            match Term::spawn(shell, &cwd, rows, cols, ui.ctx()) {
                Ok(term) => {
                    let terms = &mut self.features.terms;
                    let index = index.min(terms.tabs.len());
                    terms.tabs.insert(index, term);
                    terms.active = index;
                    terms.pending = None;
                }
                Err(e) => {
                    theme::paint_text(
                        ui,
                        body,
                        &e,
                        FontId::proportional(t.small()),
                        t.danger,
                        false,
                    );
                    return;
                }
            }
        }
        let follow = self.preferences.settings.terminal_follow;
        let terms = &mut self.features.terms;
        terms.active = terms.active.min(terms.tabs.len().saturating_sub(1));
        let Some(term) = terms.tabs.get_mut(terms.active) else {
            return;
        };
        term.resize(rows, cols);
        // Only the active tab follows the folder you browse.
        let refused = match (&want, follow) {
            (Some(w), true) => term.follow(w),
            _ => None,
        };
        if let Some(refused) = refused {
            self.notify(refused);
        }
        let Some(term) = self.features.terms.tabs.get_mut(self.features.terms.active) else {
            return;
        };

        // Input.
        let id = ui.scope_id().with("terminal-body");
        let resp = ui.interact(body, id, Sense::click_and_drag());
        if self.features.term_focus_request {
            self.features.term_focus_request = false;
            resp.request_focus();
        }
        let cell_at = |p: Pos2| -> (u16, u16) {
            let r = ((p.y - body.top()) / ch)
                .floor()
                .clamp(0.0, rows as f32 - 1.0) as u16;
            let c = ((p.x - body.left()) / cw)
                .floor()
                .clamp(0.0, cols as f32 - 1.0) as u16;
            (r, c)
        };
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let c = cell_at(p);
            term.sel = Some((c, c));
            resp.request_focus();
        } else if resp.dragged()
            && let (Some(p), Some(sel)) = (resp.interact_pointer_pos(), term.sel.as_mut())
        {
            sel.1 = cell_at(p);
        }
        if resp.clicked() {
            term.sel = None;
            resp.request_focus();
        }
        if resp.secondary_clicked() {
            resp.request_focus();
            match term.selected_text() {
                Ok(Some(text)) => {
                    ui.ctx().copy_text(text);
                    term.sel = None;
                }
                Ok(None) => match crate::winops::clipboard_text() {
                    Ok(Some(text)) => term.paste(&text),
                    Ok(None) => {}
                    Err(error) => term.session.report(error),
                },
                Err(error) => term.session.report(error),
            }
        }
        let focused = resp.has_focus();
        self.features.term_focused = focused;
        if focused && terminal_input {
            ui.memory_mut(|mem| {
                mem.set_focus_lock_filter(
                    id,
                    EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            let app_cursor = match term.parser.lock() {
                Ok(parser) => parser.screen().application_cursor(),
                Err(_) => {
                    term.session
                        .report("Terminal keyboard screen lock is poisoned.");
                    return;
                }
            };
            let events = ui.input(|i| i.events.clone());
            let mut hide = false;
            let mut typed = false;
            for ev in events {
                match ev {
                    Event::Key {
                        key: Key::Backtick,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command && !modifiers.shift => hide = true,
                    Event::Text(s) => {
                        term.send(s.as_bytes());
                        typed = true;
                    }
                    Event::Paste(s) => {
                        term.paste(&s);
                        typed = true;
                    }
                    Event::Copy => match term.selected_text() {
                        Ok(Some(text)) => {
                            ui.ctx().copy_text(text);
                            term.sel = None;
                        }
                        Ok(None) => {
                            term.send(b"\x03");
                            typed = true;
                        }
                        Err(error) => term.session.report(error),
                    },
                    Event::Cut => term.send(b"\x18"),
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if term.exited() && key == Key::Enter {
                            term.restart = true;
                        } else if let Some(b) = key_bytes(key, modifiers, app_cursor) {
                            term.send(&b);
                            typed = true;
                        }
                    }
                    _ => {}
                }
            }
            if typed {
                term.sel = None;
                term.scroll_to_bottom();
            }
            if hide {
                self.features.term_open = false;
                self.features.term_focused = false;
                return;
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0 {
                match term.parser.lock() {
                    Ok(mut parser) => {
                        let lines = (dy / ch).round() as i64;
                        let cur = parser.screen().scrollback() as i64;
                        parser
                            .screen_mut()
                            .set_scrollback((cur + lines).max(0) as usize);
                    }
                    Err(_) => term
                        .session
                        .report("Terminal scrolling screen lock is poisoned."),
                }
            }
        }

        // Screen.
        let painter = ui.painter_at(body.expand(2.0));
        if focused {
            painter.rect_stroke(
                body.expand(3.0),
                CornerRadius::same(4),
                Stroke::new(1.0, t.accent.gamma_multiply(0.35)),
                egui::StrokeKind::Inside,
            );
        }
        let sel = term.sel.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let in_sel = |r: u16, c: u16| sel.is_some_and(|(s, e)| (r, c) >= s && (r, c) <= e);
        let exited = term.exited();
        let Ok(p) = term.parser.lock() else {
            theme::paint_text(
                ui,
                body,
                "Terminal screen is unavailable. Restart the terminal; its resources remain owned.",
                FontId::proportional(t.small()),
                t.danger,
                false,
            );
            return;
        };
        let screen = p.screen();
        let fg_default = t.text;
        for r in 0..rows {
            let y = body.top() + r as f32 * ch;
            let mut c = 0u16;
            while c < cols {
                let Some(cell) = screen.cell(r, c) else {
                    break;
                };
                let bold = cell.bold();
                let mut fg = color(cell.fgcolor(), fg_default, bold);
                let mut bg = match cell.bgcolor() {
                    vt100::Color::Default => None,
                    b => Some(color(b, Color32::TRANSPARENT, false)),
                };
                if bg.is_none() && !cell.inverse() && fg != fg_default {
                    // The 16-colour palette is a dark scheme; keep every colour readable on this panel.
                    fg = theme::colors::legible_on(fg, t.surface, 4.5);
                }
                if cell.inverse() {
                    let old = fg;
                    fg = bg.unwrap_or(t.surface);
                    bg = Some(old);
                }
                if in_sel(r, c) {
                    bg = Some(t.accent.gamma_multiply(0.45));
                }
                if cell.dim() {
                    fg = fg.gamma_multiply(0.6);
                }
                let w = if cell.is_wide() { 2.0 } else { 1.0 };
                let x = body.left() + c as f32 * cw;
                if let Some(bg) = bg {
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x, y), Vec2::new(cw * w, ch)),
                        0,
                        bg,
                    );
                }
                let s = cell.contents();
                if !s.is_empty() && s != " " {
                    painter.text(Pos2::new(x, y), egui::Align2::LEFT_TOP, s, font.clone(), fg);
                    if cell.underline() {
                        painter.hline(x..=x + cw * w, y + ch - 1.5, Stroke::new(1.0, fg));
                    }
                }
                c += if cell.is_wide() { 2 } else { 1 };
            }
        }
        if !screen.hide_cursor() && screen.scrollback() == 0 && !exited {
            let (r, c) = screen.cursor_position();
            let rect = Rect::from_min_size(
                Pos2::new(body.left() + c as f32 * cw, body.top() + r as f32 * ch),
                Vec2::new(cw, ch),
            );
            if focused {
                painter.rect_filled(rect, 1, t.text.gamma_multiply(0.7));
            } else {
                painter.rect_stroke(rect, 1, Stroke::new(1.0, t.muted), egui::StrokeKind::Inside);
            }
        }
        drop(p);
        if exited || term.session.stopping() || term.session.error().is_some() {
            let r = Rect::from_min_size(
                Pos2::new(body.left(), body.bottom() - 26.0),
                Vec2::new(body.width(), 24.0),
            );
            painter.rect_filled(r, 4, t.surface);
            let status = term.session.error().unwrap_or(if term.session.stopping() {
                "Ending the shell and waiting for its console and workers to exit..."
            } else {
                "The shell ended with an error. Click here and press Enter to start a new one."
            });
            theme::paint_text(
                ui,
                r.shrink2(Vec2::new(8.0, 0.0)),
                status,
                FontId::proportional(t.small()),
                t.warn,
                false,
            );
            ui.interact(r, id.with("terminal-status"), Sense::hover())
                .on_hover_text(status);
        }
        if term.restart {
            if !term.session.stopping() {
                term.session.request_close();
            }
            ui.ctx().request_repaint();
        }
    }
}

/// Last character of a typical shell prompt: `PS C:\>`, `$`, `#`, oh-my-posh/starship `❯`,
/// `λ`, `»`, `➜`, or a Nerd Font glyph (private-use area).
fn prompt_end(c: char) -> bool {
    matches!(c, '>' | '$' | '#' | '%' | '❯' | '»' | 'λ' | '➜' | '→' | '❱')
        || ('\u{E000}'..='\u{F8FF}').contains(&c)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::terminal::{Cb, nz};

    #[test]
    fn recognises_prompts() {
        assert!(prompt_end('>') && prompt_end('❯') && prompt_end('$'));
        assert!(!prompt_end('a') && !prompt_end(')'));
    }

    #[test]
    fn follow_rejects_unrepresentable_native_paths() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let raw = PathBuf::from(OsString::from_wide(&[
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0xd801,
            b'x' as u16,
        ]));
        for shell in [Shell::Pwsh, Shell::Cmd, Shell::GitBash] {
            assert!(location_command(&shell, &raw).is_err());
            assert!(location_command(&shell, Path::new("C:\\folder\0alias")).is_err());
        }
    }

    #[test]
    fn closing_a_tab_keeps_a_sensible_tab_active() {
        assert_eq!(after_removal(2, 2, 2), 1, "closing the last active tab");
        assert_eq!(after_removal(1, 0, 2), 0, "a tab to the left went");
        assert_eq!(
            after_removal(0, 0, 2),
            0,
            "the right neighbour takes its place"
        );
        assert_eq!(after_removal(0, 1, 2), 0, "a tab to the right went");
        assert_eq!(after_removal(0, 0, 0), 0, "no tabs left");
    }

    #[test]
    fn keys_map_to_vt_sequences() {
        let none = Modifiers::NONE;
        assert_eq!(key_bytes(Key::Enter, none, false).unwrap(), b"\r");
        assert_eq!(key_bytes(Key::ArrowUp, none, false).unwrap(), b"\x1b[A");
        assert_eq!(key_bytes(Key::ArrowUp, none, true).unwrap(), b"\x1bOA");
        assert_eq!(
            key_bytes(Key::ArrowLeft, Modifiers::CTRL, false).unwrap(),
            b"\x1b[1;5D"
        );
        assert_eq!(key_bytes(Key::D, Modifiers::CTRL, false).unwrap(), [4]);
        assert_eq!(key_bytes(Key::Delete, none, false).unwrap(), b"\x1b[3~");
        assert!(
            key_bytes(Key::A, none, false).is_none(),
            "plain letters come as text"
        );
    }

    #[test]
    fn answers_cursor_position_queries() {
        let mut p = Parser::new_with_callbacks(nz(5), nz(20), 0, Cb::default());
        p.process(b"ab\x1b[6n");
        assert_eq!(p.callbacks().replies, b"\x1b[1;3R");
    }

    #[test]
    fn maps_colors() {
        assert_eq!(
            color(vt100::Color::Idx(1), Color32::WHITE, false),
            rgb(0xC50F1F)
        );
        assert_eq!(
            color(vt100::Color::Idx(1), Color32::WHITE, true),
            rgb(0xE74856)
        );
        assert_eq!(
            color(vt100::Color::Idx(16), Color32::WHITE, false),
            Color32::BLACK
        );
        assert_eq!(
            color(vt100::Color::Idx(232), Color32::WHITE, false),
            Color32::from_gray(8)
        );
    }
}
