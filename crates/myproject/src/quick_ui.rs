//! Instant (Everything-style) search: results update as you type, straight from the file-name
//! index. Rows are formatted only while visible, so millions of results scroll smoothly.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, FontId, Key, Layout, Pos2, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, Vec2,
};
use myproject_core::{
    entry::Entry,
    format::{format_size, format_time},
};
use myproject_index::{
    query::Query,
    store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, Index, SortBy, UNKNOWN_SIZE, Visibility},
};

use crate::{
    app::{App, Msg},
    filelist::paint_icon,
    index_svc::{Phase, SearchDone},
    theme::{self, Theme},
};

#[derive(Clone, PartialEq)]
struct Key_ {
    query: String,
    folder: Option<PathBuf>,
    sort: (SortBy, bool),
    hidden: bool,
    protected: bool,
    epoch: u64,
    changes: u64,
}

pub(crate) struct QuickSearch {
    query: String,
    this_folder: bool,
    folder: Option<PathBuf>,
    sort: (SortBy, bool),
    sent: Option<Key_>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    searching: bool,
    results: Vec<u32>,
    epoch: u64,
    elapsed: Duration,
    error: Option<String>,
    selected: Option<usize>,
    scroll_to_selected: bool,
    scroll_top: f32,
    help: bool,
    pub focus: bool,
}

impl Default for QuickSearch {
    fn default() -> Self {
        Self {
            query: String::new(),
            this_folder: false,
            folder: None,
            sort: (SortBy::Name, true),
            sent: None,
            generation: 0,
            cancel: None,
            searching: false,
            results: Vec::new(),
            epoch: u64::MAX,
            elapsed: Duration::ZERO,
            error: None,
            selected: None,
            scroll_to_selected: false,
            scroll_top: 0.0,
            help: false,
            focus: false,
        }
    }
}

impl QuickSearch {
    /// The folder "This folder" refers to; called when the window opens.
    pub fn set_folder(&mut self, folder: Option<PathBuf>) {
        self.folder = folder.filter(|f| f.is_absolute());
        if self.folder.is_none() {
            self.this_folder = false;
        }
    }
}

enum QAction {
    Open(PathBuf, bool),
    Reveal(PathBuf),
    Copy(String),
}

const SYNTAX: &[(&str, &str)] = &[
    ("report draft", "Both words (AND)"),
    ("jpg | png", "Either (OR)"),
    ("!temp", "Exclude (NOT)"),
    ("<a | b> c", "Grouping"),
    ("\"two words\"", "Exact phrase"),
    ("*.rs   ?.txt", "Wildcards match the whole name"),
    ("src\\main", "A \\ searches full paths"),
    ("ext:pdf;docx", "By extension"),
    (
        "size:>10mb   size:1mb..5mb",
        "By size (also: empty, tiny, large, huge)",
    ),
    (
        "dm:today   dm:lastweek   dm:2024",
        "Date modified (dc: for created)",
    ),
    ("file:   folder:", "Only files / only folders"),
    ("parent:\"C:\\Work\"", "Directly inside a folder"),
    (
        "case:   wfn:   path:   regex:",
        "Match case / whole name / path / regex",
    ),
];

impl App {
    pub(crate) fn quick_search_done(&mut self, generation: u64, r: Result<SearchDone, String>) {
        let q = &mut self.search.quick;
        if generation != q.generation {
            return;
        }
        q.searching = false;
        match r {
            Ok(done) => {
                let first = q.selected.and_then(|i| q.results.get(i).copied());
                q.selected = first
                    .and_then(|id| done.ids.iter().position(|&x| x == id))
                    .or((!done.ids.is_empty()).then_some(0));
                q.results = done.ids;
                q.epoch = done.epoch;
                q.elapsed = done.elapsed;
                q.error = None;
            }
            Err(e) => {
                q.results.clear();
                q.error = Some(e);
            }
        }
    }

    fn quick_key(&self) -> Option<Key_> {
        let shared = self.index.shared()?;
        let q = &self.search.quick;
        Some(Key_ {
            query: q.query.clone(),
            folder: q.this_folder.then(|| q.folder.clone()).flatten(),
            sort: q.sort,
            hidden: self.settings.show_hidden,
            protected: self.settings.show_protected,
            epoch: shared.epoch.load(Ordering::Relaxed),
            changes: shared.changes.load(Ordering::Relaxed),
        })
    }

    fn start_quick_search(&mut self, key: Key_) {
        let q = &mut self.search.quick;
        if let Some(c) = q.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let only_changes = q.sent.as_ref().is_some_and(|s| {
            s.changes != key.changes
                && Key_ {
                    changes: key.changes,
                    ..s.clone()
                } == key
        });
        q.sent = Some(key.clone());
        let query = match Query::parse(&key.query) {
            Ok(query) => query,
            Err(e) => {
                q.error = Some(e);
                q.searching = false;
                return;
            }
        };
        if !only_changes {
            q.selected = None;
            q.scroll_to_selected = true;
        }
        q.generation += 1;
        q.searching = true;
        let cancel = Arc::new(AtomicBool::new(false));
        q.cancel = Some(cancel.clone());
        let generation = q.generation;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let vis = Visibility {
            hidden: key.hidden,
            protected: key.protected,
        };
        self.index
            .search(query, key.folder, vis, key.sort, cancel, move |r| {
                if tx.send(Msg::QuickSearch(generation, Box::new(r))).is_ok() {
                    ctx.request_repaint();
                }
            });
    }

    /// The instant-search part of the Search window.
    pub(crate) fn quick_search_ui(&mut self, ui: &mut Ui) {
        let t = Theme::get(ui.ctx());
        let Some(shared) = self.index.shared().cloned() else {
            return;
        };
        if let Some(key) = self.quick_key()
            && self.search.quick.sent.as_ref() != Some(&key)
        {
            self.start_quick_search(key);
        }
        let mut actions = Vec::new();
        let q = &mut self.search.quick;

        // Query box
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut q.query)
                .id_salt("quick-query")
                .font(FontId::proportional(t.font + 3.0))
                .hint_text("Search every file by name — try  *.pdf  dm:thisweek  size:>10mb")
                .margin(Vec2::new(10.0, 7.0))
                .desired_width(ui.available_width() - 40.0);
            let resp = ui.add(edit);
            if q.focus {
                resp.request_focus();
                q.focus = false;
            }
            let n = q.results.len();
            if resp.has_focus() && n > 0 {
                let (down, up, pd, pu) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, Key::PageDown),
                        i.consume_key(egui::Modifiers::NONE, Key::PageUp),
                    )
                });
                let cur = q.selected.unwrap_or(0) as isize;
                let step = if down {
                    1
                } else if up {
                    -1
                } else if pd {
                    15
                } else if pu {
                    -15
                } else {
                    0
                };
                if step != 0 {
                    q.selected = Some((cur + step).clamp(0, n as isize - 1) as usize);
                    q.scroll_to_selected = true;
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Some(path) = selected_path(&shared.read(), q) {
                    actions.push(QAction::Open(path.0, path.1));
                }
                q.focus = true;
            }
            let help = ui
                .add(egui::Button::new(RichText::new("?").strong()).min_size(Vec2::splat(32.0)))
                .on_hover_text("Search syntax");
            if help.clicked() {
                q.help = !q.help;
            }
        });

        if q.help {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::Grid::new("quick-syntax")
                    .num_columns(2)
                    .spacing([18.0, 4.0])
                    .show(ui, |ui| {
                        for (ex, what) in SYNTAX {
                            ui.label(RichText::new(*ex).monospace().color(t.accent));
                            ui.label(RichText::new(*what).color(t.muted));
                            ui.end_row();
                        }
                    });
            });
        }

        // Scope and status
        ui.horizontal(|ui| {
            if ui.selectable_label(!q.this_folder, "Everywhere").clicked() {
                q.this_folder = false;
            }
            let folder_name = q
                .folder
                .as_deref()
                .map(|f| {
                    f.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| f.display().to_string())
                })
                .unwrap_or_else(|| "This folder".into());
            let resp = ui.add_enabled(
                q.folder.is_some(),
                egui::Button::selectable(q.this_folder, format!("In {folder_name}")),
            );
            if resp.clicked() {
                q.this_folder = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let items = shared.progress.load(Ordering::Relaxed);
                let (text, busy) = match shared.phase() {
                    Phase::Loading => ("Loading index…".to_owned(), true),
                    Phase::Scanning if items == 0 => ("Indexing…".to_owned(), true),
                    Phase::Scanning => (format!("Indexing… {} items", thousands(items)), true),
                    Phase::Refreshing => (
                        format!("{} items indexed · refreshing", thousands(items)),
                        false,
                    ),
                    Phase::Ready => (format!("{} items indexed", thousands(items)), false),
                    Phase::Failed(e) => (e, false),
                };
                if let Some(note) = shared.note() {
                    ui.label(RichText::new("⚠").color(t.warn))
                        .on_hover_text(note);
                }
                ui.label(RichText::new(text).small().color(t.muted));
                if busy {
                    ui.spinner();
                }
            });
        });

        if let Some(e) = &q.error {
            ui.label(RichText::new(e).color(t.danger));
        }

        // Results
        let row = (t.row - 2.0).max(26.0);
        let width = ui.available_width();
        let cols = column_edges(width);
        let (head, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
        for (i, (label, by)) in [
            ("Name", SortBy::Name),
            ("Folder", SortBy::Path),
            ("Size", SortBy::Size),
            ("Date modified", SortBy::Modified),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_x_y_ranges(
                head.left() + cols[i]..=head.left() + cols[i + 1],
                head.y_range(),
            );
            let resp = ui.interact(r, ui.make_persistent_id(("quick-head", i)), Sense::click());
            theme::hover_fill(ui, r, &resp, &t, 4);
            let arrow = match q.sort {
                (s, true) if s == by => " ▲",
                (s, false) if s == by => " ▼",
                _ => "",
            };
            theme::paint_text(
                ui,
                r.shrink2(Vec2::new(8.0, 0.0)),
                &format!("{label}{arrow}"),
                FontId::proportional(t.small()),
                t.muted,
                i == 2,
            );
            if resp.clicked() {
                q.sort = if q.sort.0 == by {
                    (by, !q.sort.1)
                } else {
                    // Sizes and dates read best largest/newest first.
                    (by, matches!(by, SortBy::Name | SortBy::Path))
                };
            }
        }
        ui.painter().hline(
            head.x_range(),
            head.bottom(),
            egui::Stroke::new(1.0, t.line),
        );

        let footer = 22.0;
        let list_h = (ui.available_height() - footer).max(row * 3.0);
        let current_epoch = shared.epoch.load(Ordering::Relaxed);
        let ix = shared.try_read();
        match ix {
            Some(ix) if q.epoch == current_epoch => {
                let mut area = ScrollArea::vertical()
                    .id_salt("quick-results")
                    .max_height(list_h)
                    .auto_shrink([false, false]);
                if q.scroll_to_selected {
                    q.scroll_to_selected = false;
                    if let Some(sel) = q.selected {
                        let top = q.scroll_top;
                        let y = sel as f32 * row;
                        if y < top {
                            area = area.vertical_scroll_offset(y);
                        } else if y + row > top + list_h {
                            area = area.vertical_scroll_offset(y + row - list_h);
                        }
                    } else {
                        area = area.vertical_scroll_offset(0.0);
                    }
                }
                let out = area.show_rows(ui, row, q.results.len(), |ui, range| {
                    for i in range {
                        let id = q.results[i];
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(width, row), Sense::click());
                        if id as usize >= ix.len() {
                            continue;
                        }
                        let live = ix.is_live(id);
                        let entry = entry_of(&ix, id);
                        if q.selected == Some(i) {
                            ui.painter().rect_filled(r, 4, t.selected);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 4, t.hover);
                        }
                        let icon = Rect::from_center_size(
                            Pos2::new(r.left() + cols[0] + 18.0, r.center().y),
                            Vec2::splat(18.0),
                        );
                        paint_icon(ui, icon, &entry, &t, &self.icons);
                        let color = if !live || entry.hidden {
                            t.muted
                        } else {
                            t.text
                        };
                        let font = FontId::proportional(t.font - 0.5);
                        let cell = |a: usize, pad: f32| {
                            Rect::from_x_y_ranges(
                                r.left() + cols[a] + pad..=r.left() + cols[a + 1] - 8.0,
                                r.y_range(),
                            )
                        };
                        let elided = theme::paint_text(
                            ui,
                            cell(0, 36.0),
                            &entry.display_name,
                            font.clone(),
                            color,
                            false,
                        );
                        let folder = entry
                            .path
                            .parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        theme::paint_text(ui, cell(1, 8.0), &folder, font.clone(), t.muted, false);
                        if let Some(size) = entry.size {
                            theme::paint_text(
                                ui,
                                cell(2, 8.0),
                                &format_size(size),
                                font.clone(),
                                t.muted,
                                true,
                            );
                        }
                        if let Some(m) = entry.modified {
                            theme::paint_text(
                                ui,
                                cell(3, 8.0),
                                &format_time(m),
                                font,
                                t.muted,
                                false,
                            );
                        }
                        let resp = if elided {
                            resp.on_hover_text(entry.path.display().to_string())
                        } else {
                            resp
                        };
                        if resp.clicked() || resp.secondary_clicked() {
                            q.selected = Some(i);
                        }
                        if resp.double_clicked() {
                            actions.push(QAction::Open(entry.path.clone(), entry.is_dir));
                        }
                        let path = entry.path.clone();
                        let is_dir = entry.is_dir;
                        resp.context_menu(|ui| {
                            if ui.button(theme::mi("Open")).clicked() {
                                actions.push(QAction::Open(path.clone(), is_dir));
                                ui.close();
                            }
                            if ui.button(theme::mi("Open containing folder")).clicked() {
                                actions.push(QAction::Reveal(path.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(theme::mi("Copy path")).clicked() {
                                actions.push(QAction::Copy(path.display().to_string()));
                                ui.close();
                            }
                            if ui.button(theme::mi("Copy name")).clicked() {
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                actions.push(QAction::Copy(name));
                                ui.close();
                            }
                        });
                    }
                });
                q.scroll_top = out.state.clamped_offset().y;
            }
            _ => {
                ui.allocate_space(Vec2::new(width, list_h));
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
        }

        ui.horizontal(|ui| {
            let n = q.results.len();
            let text = if q.searching && q.sent.is_some() {
                "Searching…".to_owned()
            } else {
                format!(
                    "{} result{} · {} ms",
                    thousands(n),
                    if n == 1 { "" } else { "s" },
                    q.elapsed.as_millis()
                )
            };
            ui.label(RichText::new(text).small().color(t.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("Enter opens · Right-click for more")
                        .small()
                        .color(t.faint),
                );
            });
        });

        for a in actions {
            match a {
                QAction::Open(path, true) => self.navigate(self.active, path),
                QAction::Open(path, false) => self.open_files(vec![path]),
                QAction::Reveal(path) => {
                    if let Some(parent) = path.parent() {
                        let s = self.active;
                        self.sides[s].address = None;
                        self.pane_mut(s)
                            .navigate_selecting(parent.to_path_buf(), path.clone());
                    }
                }
                QAction::Copy(text) => ui.ctx().copy_text(text),
            }
        }
    }
}

/// Left edges of the Name, Folder, Size and Date columns, plus the right edge.
fn column_edges(w: f32) -> [f32; 5] {
    let date = 150.0_f32.min(w * 0.2);
    let size = 90.0_f32.min(w * 0.12);
    let rest = (w - date - size).max(0.0);
    let name = rest * 0.48;
    [0.0, name, rest, rest + size, w]
}

fn selected_path(ix: &Index, q: &QuickSearch) -> Option<(PathBuf, bool)> {
    let id = *q.results.get(q.selected?)?;
    ((id as usize) < ix.len()).then(|| (full_path(ix, id), ix.is_dir(id)))
}

fn full_path(ix: &Index, id: u32) -> PathBuf {
    let mut p = ix.path(id);
    if !p.contains('\\') {
        p.push('\\');
    }
    PathBuf::from(p)
}

/// A file-list entry for icon painting and opening, built from the index record.
fn entry_of(ix: &Index, id: u32) -> Entry {
    let rec = ix.rec(id);
    let name = ix.name(id).to_owned();
    let is_dir = rec.flags & F_DIR != 0;
    let extension = if is_dir {
        String::new()
    } else {
        Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    Entry {
        name: OsString::from(&name),
        sort_name: String::new(),
        extension,
        path: full_path(ix, id),
        is_dir,
        is_link: rec.flags & F_REPARSE != 0,
        hidden: rec.flags & F_HIDDEN != 0,
        system: rec.flags & F_SYSTEM != 0,
        readonly: false,
        encrypted: false,
        compressed: false,
        size: (!is_dir && rec.size != UNKNOWN_SIZE).then_some(rec.size),
        modified: (rec.mtime > 0).then(|| UNIX_EPOCH + Duration::from_secs(rec.mtime as u64)),
        display_name: name,
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
