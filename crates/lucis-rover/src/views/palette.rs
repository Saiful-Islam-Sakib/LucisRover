//! Command palette (Ctrl+Shift+P) and go-to-folder (Ctrl+P) with fuzzy search.
//! In go-to mode, typing `>` switches to commands, and typing a path offers to open it.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
};

use eframe::egui::{self, Align2, Button, Key, Modifiers, RichText, ScrollArea, TextEdit};
use lucis_rover_core::{
    fuzzy,
    path::{display_path, resolve_input},
};

use crate::{
    app::{App, Msg},
    commands::{COMMANDS, Cmd},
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
    completion_query: String,
    pub(crate) completion: Option<Completion>,
}

impl Palette {
    pub fn new(mode: PaletteMode) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            focus: true,
            nav: 0,
            submit: None,
            close: false,
            completion_query: String::new(),
            completion: None,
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
            for c in COMMANDS {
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
            for (i, w) in self.workspaces.list.iter().enumerate() {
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
            for a in crate::plugins_ui::menu_items(lucis_rover_plugins::Place::Palette, None) {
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
            for b in &self.bookmarks.items {
                add("★", b.name.clone(), &b.path);
            }
            for (s, side) in self.sides.iter().enumerate() {
                if s == 1 && !self.split {
                    break;
                }
                for t in side.tabs.iter() {
                    if let Some(p) = t.path() {
                        add("⧉", name(p), p);
                    }
                }
            }
            // Subfolders of the current folder, so Ctrl+P doubles as a quick "jump into".
            let pane = self.pane(self.active);
            for i in 0..pane.len().min(5000) {
                let e = pane.entry(i);
                if e.is_dir {
                    add("📁", e.name.to_string_lossy().into_owned(), &e.path);
                }
            }
            for r in &self.recent {
                add("🕘", name(r), r);
            }
            if let Some(pl) = self.places.snapshot() {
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
        if !commands && let Some(c) = &p.completion {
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

    /// Starts listing completions for a typed path in the background (network and WSL
    /// paths can take seconds); results arrive as `Msg::Completion`.
    fn request_completion(&self, p: &mut Palette) {
        let q = p.query.trim().to_owned();
        if p.completion_query == q {
            return;
        }
        p.completion_query = q.clone();
        p.completion = None;
        if q.starts_with('>') || !q.contains(['\\', '/', ':', '%', '~']) {
            return;
        }
        let Ok(path) = resolve_input(&q, self.current(self.active).as_deref()) else {
            return;
        };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let c = complete(&path, q.ends_with(['\\', '/']));
            let _ = tx.send(Msg::Completion(q, c));
            ctx.request_repaint();
        });
    }

    /// Consumes navigation keys before any widget sees them.
    pub(crate) fn palette_keys(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.palette else { return };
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
        let Some(mut p) = self.palette.take() else {
            return;
        };
        self.request_completion(&mut p);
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
                if n == 0 {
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
            self.palette = None;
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
                    let s = self.active;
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
            self.palette = Some(p);
        }
    }
}

pub(crate) struct Completion {
    exact: Option<PathBuf>,
    children: Vec<PathBuf>,
}

impl Palette {
    /// Accepts background completion results if they're still for the current query.
    pub(crate) fn set_completion(&mut self, query: &str, c: Completion) {
        if self.completion_query == query {
            self.completion = Some(c);
        }
    }
}

/// The typed folder (if it exists) and child folders whose names start with the last
/// component — or all children when the input ends with a separator.
fn complete(path: &Path, ends_with_separator: bool) -> Completion {
    const MAX: usize = 30;
    let exact = path.is_dir().then(|| path.to_path_buf());
    let (dir, prefix) = match path.parent() {
        Some(parent) if !ends_with_separator => (
            parent,
            path.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
        ),
        _ => (path, String::new()),
    };
    let mut children: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .take(20_000)
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .to_lowercase()
                        .starts_with(&prefix)
                })
                .filter(|e| {
                    e.file_type()
                        .is_ok_and(|t| t.is_dir() || (t.is_symlink() && e.path().is_dir()))
                })
                .map(|e| e.path())
                .filter(|p| Some(p) != exact.as_ref())
                .collect()
        })
        .unwrap_or_default();
    children.sort_by_cached_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    children.truncate(MAX);
    Completion { exact, children }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_child_folders() {
        let root = std::env::temp_dir().join(format!("mp-complete-{}", std::process::id()));
        for d in ["alpha", "Alps", "beta"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("alpine.txt"), b"").unwrap();
        let names = |c: &Completion| -> Vec<String> {
            c.children
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };

        let c = complete(&root.join("al"), false);
        assert!(c.exact.is_none());
        assert_eq!(
            names(&c),
            ["alpha", "Alps"],
            "folders only, case-insensitive"
        );

        let c = complete(&root, true);
        assert_eq!(c.exact.as_deref(), Some(root.as_path()));
        assert_eq!(names(&c), ["alpha", "Alps", "beta"]);

        let c = complete(&root.join("beta"), false);
        assert!(
            c.exact.is_some() && c.children.is_empty(),
            "no duplicate of exact"
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
