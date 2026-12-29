//! Command palette (Ctrl+Shift+P) and go-to-folder (Ctrl+P) with fuzzy search.
//! In go-to mode, typing `>` switches to commands, and typing a path offers to open it.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Button, Key, Modifiers, RichText, ScrollArea, TextEdit};
use lucis_rover_core::{fuzzy, path::display_path};

use crate::{
    app::App,
    commands::{COMMANDS, Cmd, Source},
    ui::repaint::wake,
};

const MAX_ITEMS: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaletteMode {
    Commands,
    GoTo,
}

pub(crate) struct Palette {
    mode: PaletteMode,
    query: String,
    selected: usize,
    focus: bool,
    nav: isize,
    submit: Option<bool>,
    close: bool,
}

impl Palette {
    pub(crate) fn mode(&self) -> PaletteMode {
        self.mode
    }

    pub fn new(mode: PaletteMode) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            focus: true,
            nav: 0,
            submit: None,
            close: false,
        }
    }
}

enum Target {
    Cmd(Cmd),
    Path(PathBuf),
    Workspace(String),
    Plugin(crate::plugins_ui::ActionRef),
}

struct Item {
    target: Target,
    label: String,
    detail: String,
}

impl App {
    fn palette_items(&self, p: &Palette) -> Vec<Item> {
        let (commands, query) = match p.query.strip_prefix('>') {
            Some(rest) => (true, rest.trim()),
            None => (p.mode == PaletteMode::Commands, p.query.trim()),
        };
        let mut items: Vec<Item> = Vec::new();
        if commands {
            let keymap = crate::keymap::get(&self.ctx);
            for c in COMMANDS.iter().filter(|info| info.enabled(Source::Palette)) {
                let detail = keymap
                    .keys(c.cmd)
                    .first()
                    .map(|k| self.ctx.format_shortcut(k))
                    .unwrap_or_default();
                items.push(Item {
                    target: Target::Cmd(c.cmd),
                    label: c.label.into(),
                    detail,
                });
            }
            for (i, w) in self.features.workspaces.list.iter().enumerate() {
                items.push(Item {
                    target: Target::Workspace(w.name.clone()),
                    label: format!("Open workspace: {}", w.name),
                    detail: if i < crate::workspaces::SHORTCUTS {
                        format!("Alt+Shift+{}", i + 1)
                    } else {
                        String::new()
                    },
                });
            }
            for a in crate::plugins_ui::menu_items(
                &self.features.plugins.active,
                lucis_rover_plugins::Place::Palette,
                None,
            ) {
                let detail = match a.shortcut {
                    Some(k) => self.ctx.format_shortcut(&k),
                    None => format!("{} plugin", a.plugin_name),
                };
                items.push(Item {
                    target: Target::Plugin(a.r),
                    label: a.title,
                    detail,
                });
            }
        } else {
            let mut seen = std::collections::HashSet::new();
            let mut add = |icon: &str, label: String, path: &Path| {
                if seen.insert(path.to_path_buf()) {
                    items.push(Item {
                        target: Target::Path(path.to_path_buf()),
                        label: format!("{icon} {label}"),
                        detail: display_path(path),
                    });
                }
            };
            let name = |p: &Path| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| display_path(p))
            };
            for b in &self.features.bookmarks.items {
                add("★", b.name.clone(), &b.path);
            }
            for (s, side) in self.navigation.sides.iter().enumerate() {
                if s == 1 && !self.navigation.split {
                    break;
                }
                for t in side.tabs.iter() {
                    if let Some(p) = t.path() {
                        add("⧉", name(p), p);
                    }
                }
            }
            // Subfolders of the current folder, so Ctrl+P doubles as a quick "jump into".
            let pane = self.pane(self.navigation.active);
            for i in 0..pane.len().min(5000) {
                let e = pane.entry(i);
                if e.is_dir {
                    add("📁", e.name.to_string_lossy().into_owned(), &e.path);
                }
            }
            for r in &self.navigation.recent {
                add("🕘", name(r), r);
            }
            if let Some(pl) = self.services.places.snapshot() {
                for (kind, path) in &pl.quick {
                    add(
                        "",
                        crate::ui::places::known_folder(*kind).0.to_owned(),
                        path,
                    );
                }
                for d in &pl.drives {
                    add("💾", d.title(), &d.root);
                }
                for w in &pl.wsl {
                    add("🐧", name(w), w);
                }
            }
        }

        // Names (and command labels) count most; a match only in the full path ranks below
        // every name match, so "users" finds the Users folder rather than everything under it.
        let mut scored: Vec<(i32, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| {
                if query.is_empty() {
                    return Some((0, i));
                }
                let by_label = fuzzy::score(query, &it.label);
                let by_path = fuzzy::score(query, &it.detail).map(|s| s - 10_000);
                by_label.max(by_path).map(|s| (s, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut slots: Vec<Option<Item>> = items.into_iter().map(Some).collect();
        let mut out: Vec<Item> = scored
            .into_iter()
            .take(MAX_ITEMS)
            .filter_map(|(_, i)| slots[i].take())
            .collect();

        // A typed path: the folder itself if it exists, then matching child folders.
        if !commands && let Some(c) = self.services.path_completions.snapshot() {
            let extra = c
                .exact
                .iter()
                .map(|path| Item {
                    label: "Open typed path".into(),
                    detail: display_path(path),
                    target: Target::Path(path.clone()),
                })
                .chain(c.children.iter().map(|path| Item {
                    label: format!(
                        "📁 {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    detail: display_path(path),
                    target: Target::Path(path.clone()),
                }));
            out.splice(0..0, extra);
        }
        out
    }

    fn request_completion(&mut self, p: &Palette) {
        let base = self.current(self.navigation.active);
        self.services.path_completions.request(
            &p.query,
            base.as_deref(),
            p.mode == PaletteMode::Commands,
            &wake(&self.ctx),
        );
    }

    /// Consumes navigation keys before any widget sees them.
    pub(crate) fn palette_keys(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.presentation.palette else {
            return;
        };
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                p.nav += 1;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                p.nav -= 1;
            }
            if i.consume_key(Modifiers::NONE, Key::PageDown) {
                p.nav += 10;
            }
            if i.consume_key(Modifiers::NONE, Key::PageUp) {
                p.nav -= 10;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Enter) {
                p.submit = Some(true);
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                p.submit = Some(false);
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                p.close = true;
            }
        });
    }

    pub(crate) fn palette_window(&mut self, ctx: &egui::Context) {
        if self.presentation.palette.is_none() {
            self.services.path_completions.clear();
        }
        let notices = self.services.path_completions.poll();
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
        let Some(mut p) = self.presentation.palette.take() else {
            return;
        };
        self.request_completion(&p);
        let items = self.palette_items(&p);
        let n = items.len();
        let moved = p.nav != 0;
        if n > 0 {
            p.selected = (p.selected as isize + p.nav).clamp(0, n as isize - 1) as usize;
        } else {
            p.selected = 0;
        }
        p.nav = 0;
        let mut chosen = p
            .submit
            .take()
            .and_then(|tab| (n > 0).then_some((p.selected, tab)));

        let hint = match p.mode {
            PaletteMode::Commands => "Type a command…",
            PaletteMode::GoTo => "Go to folder: type a name or path, or > for commands",
        };
        let window = egui::Window::new("palette")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
            .default_width(600.0)
            .show(ctx, |ui| {
                let before = p.query.clone();
                let resp = ui.add(
                    TextEdit::singleline(&mut p.query)
                        .id_salt("palette-query")
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut p.focus) {
                    resp.request_focus();
                }
                if p.query != before {
                    p.selected = 0;
                }
                ui.separator();
                if let Some(error) = self.services.path_completions.diagnostic() {
                    let mut retry = false;
                    crate::ui::widgets::message_bar_with(
                        ui,
                        crate::ui::widgets::Severity::Warning,
                        error,
                        |ui| {
                            retry = ui
                                .add(
                                    crate::ui::widgets::icon_text(
                                        crate::theme::glyph::REFRESH,
                                        "Retry",
                                    )
                                    .small(),
                                )
                                .clicked()
                        },
                    );
                    if retry {
                        self.services.path_completions.retry();
                    }
                } else if n == 0 {
                    ui.label(RichText::new("No matches").weak());
                }
                ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                    for (i, item) in items.iter().enumerate() {
                        let r = ui.add(
                            Button::selectable(i == p.selected, item.label.as_str())
                                .right_text(RichText::new(&item.detail).weak())
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                        );
                        if r.clicked() {
                            let ctrl = ui.input(|i| i.modifiers.command);
                            chosen = Some((i, ctrl));
                        }
                        if r.middle_clicked() {
                            chosen = Some((i, true));
                        }
                        if moved && i == p.selected {
                            r.scroll_to_me(None);
                        }
                    }
                });
                ui.label(
                    RichText::new("Enter: open • Ctrl+Enter: new tab • Esc: close")
                        .small()
                        .weak(),
                );
            });

        if let Some(w) = window {
            let clicked_outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|pos| !w.response.rect.contains(pos))
            });
            if clicked_outside {
                p.close = true;
            }
        }
        if let Some((i, new_tab)) = chosen {
            self.presentation.palette = None;
            self.services.path_completions.clear();
            match &items[i].target {
                Target::Cmd(c) => self.run(*c),
                Target::Workspace(n) => {
                    let n = n.clone();
                    self.open_workspace(&n);
                }
                Target::Plugin(r) => {
                    let r = r.clone();
                    self.run_plugin(&r, lucis_rover_plugins::Place::Palette);
                }
                Target::Path(path) => {
                    let s = self.navigation.active;
                    if new_tab {
                        self.open_tab(s, path.clone(), true);
                    } else {
                        self.navigate(s, path.clone());
                    }
                }
            }
            return;
        }
        if !p.close {
            self.presentation.palette = Some(p);
        } else {
            self.services.path_completions.clear();
        }
    }
}
