//! Pane activation, shortcut consumption and file-list keyboard navigation.

use super::App;
use crate::{
    commands::{Cmd, Source},
    settings::ViewMode,
    theme::Theme,
};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

impl App {
    /// Clicking anywhere in a pane makes it the active one (uses last frame's layout).
    pub(super) fn activate_side_under_pointer(&mut self, ctx: &egui::Context) {
        if !self.navigation.split {
            return;
        }
        let pos = ctx.input(|i| {
            (i.pointer.any_pressed() || i.pointer.button_pressed(PointerButton::Extra1))
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(pos) = pos
            && let Some(s) = (0..2).find(|&s| self.navigation.sides[s].rect.contains(pos))
        {
            self.navigation.active = s;
        }
    }

    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let mut fired = Vec::new();
        let mut tab_index = None;
        let mut bookmark_key = None;
        let mut workspace_key = None;
        let plugin_keys = if typing {
            Vec::new()
        } else {
            crate::plugins_ui::shortcuts(&self.features.plugins.active)
        };
        let mut plugin_fired = Vec::new();
        let keymap = crate::keymap::get(ctx);
        ctx.input_mut(|i| {
            for (info, keys) in keymap.iter() {
                if info.enabled(Source::Keyboard { typing })
                    && keys.iter().any(|k| crate::keymap::consume(i, k))
                {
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
        self.presentation.by_keyboard = true;
        for cmd in fired {
            self.run(cmd);
        }
        self.presentation.by_keyboard = false;
        if let Some(n) = workspace_key {
            self.open_workspace_by_number(n);
        }
        if let Some(n) = bookmark_key {
            match self.features.bookmarks.by_shortcut(n) {
                Some(b) => {
                    let p = b.path.clone();
                    self.open_bookmark(p);
                }
                None => self.notify(format!("No bookmark uses Ctrl+Alt+{n}")),
            }
        }
        if let Some(n) = tab_index {
            let tabs = &mut self.navigation.sides[self.navigation.active].tabs;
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
    pub(super) fn list_keys(&mut self, ctx: &egui::Context) {
        let s = self.navigation.active;
        if self.archive_tab_keys(ctx, s) {
            return;
        }
        let height = self.navigation.sides[s].rect.height();
        let row = Theme::get(ctx).row;
        let rows = if height.is_finite() {
            (height / row) as isize
        } else {
            0
        };
        let view = self.navigation.sides[s].tabs.active().view;
        let columns = view == ViewMode::Columns;
        let grid = view != ViewMode::Details && !columns;
        let cols = self.navigation.sides[s].grid_cols.max(1) as isize;
        let (step, page) = if grid {
            (cols, (rows / 3).max(1) * cols)
        } else {
            (1, rows.saturating_sub(6).max(1))
        };
        let mut activate = false;
        let mut enter: Option<PathBuf> = None;
        let mut text = String::new();
        let mut leave_results = false;
        let p = &mut self.navigation.sides[s].tabs.active_mut().pane;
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
                if !p.filter().is_empty() {
                    p.set_filter(String::new());
                } else if p.is_results() && p.selected_entries().next().is_none() {
                    leave_results = true;
                } else {
                    p.clear_selection();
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
        // Esc with nothing selected leaves Search in files results (the search box's own
        // results end from the box).
        let tab = self.navigation.sides[s].tabs.active_mut();
        if leave_results && tab.search.files.is_some() {
            tab.search.clear();
            tab.pane.end_results();
        }
        if activate {
            self.activate(s);
        }
        if let Some(dir) = enter {
            self.navigate(s, dir);
        }
        if !text.is_empty() && !(self.navigation.type_ahead.0.is_empty() && text.trim().is_empty())
        {
            if self.navigation.type_ahead.1.elapsed() > Duration::from_millis(900) {
                self.navigation.type_ahead.0.clear();
            }
            self.navigation.type_ahead.0.push_str(&text.to_lowercase());
            self.navigation.type_ahead.1 = Instant::now();
            let prefix = self.navigation.type_ahead.0.clone();
            self.pane_mut(s).select_by_prefix(&prefix);
        }
    }
}
