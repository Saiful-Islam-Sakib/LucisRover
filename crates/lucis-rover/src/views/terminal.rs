//! The embedded terminal panel: a real console (ConPTY via `portable-pty`) rendered from a
//! `vt100` screen. It runs PowerShell 7 when installed (Windows PowerShell otherwise), follows
//! the folder you browse when it's sitting at a prompt, and supports selection, copy (Ctrl+C
//! with a selection), paste (Ctrl+V or right-click) and scrollback.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{
    Color32, CornerRadius, Event, EventFilter, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke,
    Ui, Vec2,
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::app::App;
use crate::theme::{self, Theme, glyph};

const SCROLLBACK: usize = 5000;
const FONT_SIZE: f32 = 13.0;
const HEADER_H: f32 = 30.0;

/// Collects what the screen parser can't act on by itself.
#[derive(Default)]
struct Cb {
    title: String,
    /// Answers to queries (ConPTY asks for the cursor position at startup).
    replies: Vec<u8>,
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if c == 'n' && i1.is_none() && params.first().and_then(|p| p.first()) == Some(&6) {
            let (r, c) = screen.cursor_position();
            self.replies
                .extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
        }
    }
}

type Parser = vt100::Parser<Cb>;

pub(crate) struct Term {
    parser: Arc<Mutex<Parser>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    exited: Arc<AtomicBool>,
    size: (u16, u16),
    pub shell: &'static str,
    /// The folder the shell was last sent to.
    synced: Option<PathBuf>,
    /// Text selection as (row, col) in screen cells: anchor and current end.
    sel: Option<((u16, u16), (u16, u16))>,
}

impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
}

fn shell() -> &'static str {
    if on_path("pwsh.exe") {
        "pwsh.exe"
    } else {
        "powershell.exe"
    }
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v.max(1)).unwrap_or(std::num::NonZeroU16::MIN)
}

impl Term {
    pub fn spawn(cwd: &Path, rows: u16, cols: u16, ctx: &egui::Context) -> Result<Self, String> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| format!("Couldn't open a console: {e}"))?;
        let shell = shell();
        let mut cmd = CommandBuilder::new(shell);
        cmd.arg("-NoLogo");
        cmd.cwd(cwd);
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Couldn't start {shell}: {e}"))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(
            pair.master.take_writer().map_err(|e| e.to_string())?,
        ));
        let parser = Arc::new(Mutex::new(Parser::new_with_callbacks(
            nz(rows),
            nz(cols),
            SCROLLBACK,
            Cb::default(),
        )));
        let exited = Arc::new(AtomicBool::new(false));
        let (p, w, x, ctx) = (parser.clone(), writer.clone(), exited.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("terminal-read".into())
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let replies = {
                                let Ok(mut p) = p.lock() else { break };
                                p.process(&buf[..n]);
                                std::mem::take(&mut p.callbacks_mut().replies)
                            };
                            if !replies.is_empty()
                                && let Ok(mut w) = w.lock()
                            {
                                let _ = w.write_all(&replies);
                                let _ = w.flush();
                            }
                            ctx.request_repaint();
                        }
                    }
                }
                x.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            parser,
            writer,
            master: pair.master,
            child,
            exited,
            size: (rows, cols),
            shell,
            synced: Some(cwd.to_path_buf()),
            sel: None,
        })
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::Relaxed)
    }

    pub fn send(&self, bytes: &[u8]) {
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(nz(rows), nz(cols));
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn title(&self) -> String {
        self.parser
            .lock()
            .map(|p| p.callbacks().title.clone())
            .unwrap_or_default()
    }

    /// Changes the shell's folder when it's idle at a prompt (nothing typed, no full-screen
    /// app); otherwise waits for a later frame.
    fn follow(&mut self, want: &Path) {
        if self.synced.as_deref() == Some(want) || self.exited() {
            return;
        }
        let at_prompt = self.parser.lock().is_ok_and(|p| {
            let s = p.screen();
            if s.alternate_screen() || s.scrollback() > 0 {
                return false;
            }
            let (row, col) = s.cursor_position();
            let cols = s.size().1.get();
            let before = s.contents_between(row, 0, row, col);
            let line = s.contents_between(row, 0, row, cols);
            before.trim_end().chars().last().is_some_and(prompt_end)
                && line.trim_end() == before.trim_end()
        });
        if !at_prompt {
            return;
        }
        let p = want.to_string_lossy().replace('\'', "''");
        self.send(format!("Set-Location -LiteralPath '{p}'\r").as_bytes());
        self.synced = Some(want.to_path_buf());
    }

    fn paste(&self, text: &str) {
        let bracketed = self
            .parser
            .lock()
            .is_ok_and(|p| p.screen().bracketed_paste());
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            self.send(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.send(text.as_bytes());
        }
    }

    fn scroll_to_bottom(&self) {
        if let Ok(mut p) = self.parser.lock() {
            p.screen_mut().set_scrollback(0);
        }
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        let p = self.parser.lock().ok()?;
        let text = p.screen().contents_between(s.0, s.1, e.0, e.1 + 1);
        (!text.is_empty()).then_some(text)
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
    Restart,
    Hide,
    Close,
}

impl App {
    pub(crate) fn toggle_terminal(&mut self) {
        self.term_open = !self.term_open;
        self.term_focus_request = self.term_open;
        if !self.term_open {
            self.term_focused = false;
        }
    }

    /// The folder the terminal should be in: the active pane's folder when it's a real one.
    fn term_folder(&self) -> Option<PathBuf> {
        self.current(self.active)
            .filter(|p| !lucis_rover_core::path::is_page(p) && p.is_dir())
    }

    pub(crate) fn terminal_panel(&mut self, ui: &mut Ui) {
        let t = Theme::get(ui.ctx());
        let full = ui.max_rect();
        ui.allocate_rect(full, Sense::hover());
        let header = Rect::from_min_size(full.min, Vec2::new(full.width(), HEADER_H));
        let body = Rect::from_min_max(
            Pos2::new(full.left() + 10.0, header.bottom()),
            Pos2::new(full.right() - 6.0, full.bottom() - 6.0),
        );

        // Header: title and buttons.
        let title = match &self.term {
            Some(term) => {
                let t = term.title();
                if t.is_empty() {
                    term.shell.trim_end_matches(".exe").to_owned()
                } else {
                    t
                }
            }
            None => "Terminal".to_owned(),
        };
        theme::paint_glyph(
            ui,
            Pos2::new(header.left() + 18.0, header.center().y),
            glyph::TERMINAL,
            13.0,
            t.muted,
        );
        theme::paint_text(
            ui,
            Rect::from_x_y_ranges(
                header.left() + 32.0..=header.right() - 110.0,
                header.y_range(),
            ),
            &title,
            FontId::proportional(t.small()),
            t.muted,
            false,
        );
        let mut action = None;
        let mut bx = header.right() - 18.0;
        for (g, tip, a) in [
            (
                glyph::CLOSE,
                "Close terminal (ends the shell)",
                HeaderAction::Close,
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
            theme::hover_fill(ui, r, &resp, &t, 4);
            theme::paint_glyph(ui, r.center(), g, 11.0, t.muted);
            if resp.clicked() {
                action = Some(a);
            }
            bx -= 28.0;
        }
        match action {
            Some(HeaderAction::Restart) => self.term = None,
            Some(HeaderAction::Hide) => {
                self.term_open = false;
                self.term_focused = false;
                return;
            }
            Some(HeaderAction::Close) => {
                self.term = None;
                self.term_open = false;
                self.term_focused = false;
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
        if self.term.is_none() {
            let cwd = want
                .clone()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("C:\\"));
            match Term::spawn(&cwd, rows, cols, ui.ctx()) {
                Ok(term) => self.term = Some(term),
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
        let Some(term) = &mut self.term else {
            return;
        };
        term.resize(rows, cols);
        if self.settings.terminal_follow
            && let Some(w) = &want
        {
            term.follow(w);
        }

        // Input.
        let id = ui.scope_id().with("terminal-body");
        let resp = ui.interact(body, id, Sense::click_and_drag());
        if self.term_focus_request {
            self.term_focus_request = false;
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
            if let Some(text) = term.selected_text() {
                ui.ctx().copy_text(text);
                term.sel = None;
            } else if let Some(text) = crate::winops::clipboard_text() {
                term.paste(&text);
            }
        }
        let focused = resp.has_focus();
        self.term_focused = focused;
        if focused {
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
            let app_cursor = term
                .parser
                .lock()
                .is_ok_and(|p| p.screen().application_cursor());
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
                    Event::Copy => {
                        if let Some(text) = term.selected_text() {
                            ui.ctx().copy_text(text);
                            term.sel = None;
                        } else {
                            term.send(b"\x03");
                            typed = true;
                        }
                    }
                    Event::Cut => term.send(b"\x18"),
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if term.exited() && key == Key::Enter {
                            self.term_restart = true;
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
                self.term_open = false;
                self.term_focused = false;
                return;
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy != 0.0
                && let Ok(mut p) = term.parser.lock()
            {
                let lines = (dy / ch).round() as i64;
                let cur = p.screen().scrollback() as i64;
                p.screen_mut().set_scrollback((cur + lines).max(0) as usize);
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
        if exited {
            let r = Rect::from_min_size(
                Pos2::new(body.left(), body.bottom() - 26.0),
                Vec2::new(body.width(), 24.0),
            );
            painter.rect_filled(r, 4, t.surface);
            theme::paint_text(
                ui,
                r.shrink2(Vec2::new(8.0, 0.0)),
                "The shell has exited. Click here and press Enter to start a new one.",
                FontId::proportional(t.small()),
                t.warn,
                false,
            );
        }
        if self.term_restart {
            self.term_restart = false;
            self.term = None;
            self.term_focus_request = true;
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

    #[test]
    fn recognises_prompts() {
        assert!(prompt_end('>') && prompt_end('❯') && prompt_end('$'));
        assert!(!prompt_end('a') && !prompt_end(')'));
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
