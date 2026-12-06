//! Column view (Finder's "Miller columns"): the parent folders side by side, the current folder
//! as a full-featured list, and a preview column for the item under the cursor.
//!
//! Only the current folder is a real `Pane`; the other columns are light listings loaded on
//! background threads and cached until they scroll out of view.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    thread,
};

use eframe::egui::{FontId, Id, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2};
use lucis_rover_core::{
    entry::Entry,
    format::{format_size, format_time},
    path::is_page,
    sort::natural_cmp,
};

use crate::{
    app::{App, Msg},
    filelist::{paint_icon, shown_name},
    theme::{self, Theme, glyph},
};

/// Listings of the folders shown beside the current one; `None` while loading.
#[derive(Default)]
pub(crate) struct ColumnCache {
    lists: HashMap<PathBuf, Option<Vec<Entry>>>,
}

impl ColumnCache {
    pub(crate) fn set(&mut self, path: PathBuf, entries: Vec<Entry>) {
        if let Some(slot) = self.lists.get_mut(&path) {
            *slot = Some(entries);
        }
    }

    /// Drops every listing, e.g. after the hidden-items setting changed.
    pub(crate) fn invalidate(&mut self) {
        self.lists.clear();
    }
}

/// The folders whose listings fill the columns left of the current one, outermost first.
pub(crate) fn chain(current: &Path) -> Vec<PathBuf> {
    if is_page(current) {
        return Vec::new();
    }
    let mut v: Vec<PathBuf> = current.ancestors().skip(1).map(Path::to_path_buf).collect();
    v.reverse();
    v
}

/// Folders first, then natural name order — Finder's default.
fn sort_entries(v: &mut [Entry]) {
    v.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural_cmp(&a.sort_name, &b.sort_name))
    });
}

fn list_folder(path: &Path, show_hidden: bool, show_protected: bool) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut v: Vec<Entry> = rd
        .flatten()
        .filter_map(|de| Entry::from_dir_entry(&de).ok())
        .filter(|e| (show_hidden || !e.hidden) && (show_protected || !(e.hidden && e.system)))
        .collect();
    sort_entries(&mut v);
    v
}

enum ColAction {
    /// Go to `0`, selecting `1` there.
    Select(PathBuf, PathBuf),
    Go(PathBuf),
    Open(PathBuf),
}

/// Column view geometry: (number of parent columns shown, column width).
fn geometry(width: f32, count: usize, parents: usize) -> (usize, f32) {
    let count = count.max(2);
    let shown = parents.min(count - 2);
    (shown, (width / count as f32).floor())
}

impl App {
    fn wanted_listing(&mut self, path: &Path) -> Option<&Vec<Entry>> {
        if !self.column_cache.lists.contains_key(path) {
            self.column_cache.lists.insert(path.to_path_buf(), None);
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            let (hidden, protected) = (self.settings.show_hidden, self.settings.show_protected);
            let p = path.to_path_buf();
            thread::spawn(move || {
                let v = list_folder(&p, hidden, protected);
                if tx.send(Msg::ColumnList(p, v)).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        self.column_cache.lists.get(path).and_then(Option::as_ref)
    }

    /// Lays out the columns and draws the current folder with the regular list renderer.
    pub(crate) fn column_view(&mut self, ui: &mut Ui, s: usize) {
        let t = Theme::get(ui.ctx());
        let full = ui.available_rect_before_wrap();
        let Some(current) = self.pane(s).current().map(Path::to_path_buf) else {
            return;
        };
        let parents = chain(&current);
        let count = self.settings.column_count as usize;
        let (shown, col_w) = geometry(full.width(), count, parents.len());
        let visible = &parents[parents.len() - shown..];

        // The item under the cursor fills the preview column when it's the only one selected.
        let peek = {
            let p = self.pane(s);
            p.cursor_entry()
                .filter(|_| p.selection_summary().0 <= 1)
                .cloned()
        };
        let mut keep: Vec<PathBuf> = visible.to_vec();
        if let Some(e) = peek.as_ref().filter(|e| e.is_dir) {
            keep.push(e.path.clone());
        }
        self.column_cache.lists.retain(|p, _| keep.contains(p));

        let mut action = None;
        for (i, folder) in visible.iter().enumerate() {
            let rect = Rect::from_x_y_ranges(
                full.left() + i as f32 * col_w..=full.left() + (i + 1) as f32 * col_w,
                full.y_range(),
            );
            let next = visible.get(i + 1).unwrap_or(&current).clone();
            let a = self.listing_column(ui, s, rect, folder, Some(&next), &t);
            action = action.or(a);
            separator(ui, rect, &t);
        }

        let cur_rect = Rect::from_x_y_ranges(
            full.left() + shown as f32 * col_w..=full.left() + (shown + 1) as f32 * col_w,
            full.y_range(),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(cur_rect));
        self.file_list(&mut child, s, &t);
        separator(ui, cur_rect, &t);

        let peek_rect = Rect::from_x_y_ranges(cur_rect.right()..=full.right(), full.y_range());
        match peek {
            Some(e) if e.is_dir => {
                let a = self.listing_column(ui, s, peek_rect, &e.path, None, &t);
                action = action.or(a);
            }
            Some(e) => self.preview_column(ui, peek_rect, &e, &t),
            None => {}
        }

        match action {
            Some(ColAction::Select(dir, item)) => {
                self.sides[s].address = None;
                self.pane_mut(s).navigate_selecting(dir, item);
            }
            Some(ColAction::Go(dir)) => self.navigate(s, dir),
            Some(ColAction::Open(file)) => self.open_files(vec![file]),
            None => {}
        }
    }

    /// One parent (or preview) column; `highlight` is the child of `folder` that's on the path.
    fn listing_column(
        &mut self,
        ui: &mut Ui,
        s: usize,
        rect: Rect,
        folder: &Path,
        highlight: Option<&Path>,
        t: &Theme,
    ) -> Option<ColAction> {
        self.wanted_listing(folder)?;
        // Borrowed out of the cache for the frame so the icon cache and settings stay usable.
        let list = self.column_cache.lists.get_mut(folder)?.take()?;
        let action = self.paint_listing(ui, s, rect, folder, highlight, &list, t);
        self.column_cache
            .lists
            .insert(folder.to_path_buf(), Some(list));
        action
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_listing(
        &self,
        ui: &mut Ui,
        s: usize,
        rect: Rect,
        folder: &Path,
        highlight: Option<&Path>,
        list: &[Entry],
        t: &Theme,
    ) -> Option<ColAction> {
        let (icons, settings) = (&self.icons, &self.settings);
        let mut action = None;
        let row = (t.row - 4.0).max(28.0);
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(Vec2::new(6.0, 4.0))));
        let width = child.available_width();
        let hl_pos = highlight.and_then(|h| list.iter().position(|e| e.path == h));
        let scroll_key = (s, folder.to_path_buf());
        let mut scroll = ScrollArea::vertical()
            .id_salt(("col", &scroll_key))
            .auto_shrink(false);
        // Bring the highlighted item into view the first time this column is drawn.
        let seen_id = Id::unique(("col-seen", &scroll_key, highlight.map(Path::to_path_buf)));
        let seen = child
            .ctx()
            .data(|d| d.get_temp::<bool>(seen_id).unwrap_or(false));
        if !seen && let Some(p) = hl_pos {
            let y = p as f32 * row - rect.height() / 3.0;
            scroll = scroll.vertical_scroll_offset(y.max(0.0));
            child.ctx().data_mut(|d| d.insert_temp(seen_id, true));
        }
        if list.is_empty() {
            let g = theme::galley(
                &child,
                "This folder is empty",
                FontId::proportional(t.small()),
                t.muted,
                width,
            );
            let pos = Pos2::new(rect.center().x - g.size().x / 2.0, rect.top() + 24.0);
            child.painter().galley(pos, g, t.muted);
            return None;
        }
        scroll.show_rows(&mut child, row, list.len(), |ui, range| {
            for i in range {
                let e = &list[i];
                let (r, resp) = ui.allocate_exact_size(Vec2::new(width, row), Sense::click());
                let on_path = hl_pos == Some(i);
                if on_path {
                    theme::gloss_fill(ui.painter(), r, 5.0, t.selected.gamma_multiply(0.75), t);
                } else if resp.hovered() {
                    theme::gloss_fill(ui.painter(), r, 5.0, t.hover, t);
                }
                let icon_rect = Rect::from_center_size(
                    Pos2::new(r.left() + 17.0, r.center().y),
                    Vec2::splat(18.0),
                );
                paint_icon(ui, icon_rect, e, t, icons);
                let right = if e.is_dir {
                    r.right() - 22.0
                } else {
                    r.right() - 8.0
                };
                let name_rect = Rect::from_x_y_ranges(r.left() + 35.0..=right, r.y_range());
                let color = if e.hidden || e.system {
                    t.muted
                } else {
                    t.text
                };
                let elided = theme::paint_text(
                    ui,
                    name_rect,
                    shown_name(e, settings),
                    FontId::proportional(t.font - 0.5),
                    color,
                    false,
                );
                if e.is_dir {
                    theme::paint_glyph(
                        ui,
                        Pos2::new(r.right() - 11.0, r.center().y),
                        glyph::CHEVRON_RIGHT,
                        8.0,
                        if on_path { t.text } else { t.faint },
                    );
                }
                let resp = if elided {
                    resp.on_hover_text(&e.display_name)
                } else {
                    resp
                };
                if resp.double_clicked() && !e.is_dir {
                    action = Some(ColAction::Open(e.path.clone()));
                } else if resp.clicked() || resp.middle_clicked() {
                    action = Some(ColAction::Select(folder.to_path_buf(), e.path.clone()));
                    if resp.middle_clicked() && e.is_dir {
                        action = Some(ColAction::Go(e.path.clone()));
                    }
                }
            }
        });
        action
    }

    /// The last column when a file is under the cursor: a large icon and its details.
    fn preview_column(&self, ui: &mut Ui, rect: Rect, e: &Entry, t: &Theme) {
        let inner = rect.shrink(20.0);
        let icon = (inner.width() * 0.45).clamp(48.0, 160.0);
        let icon_rect = Rect::from_center_size(
            Pos2::new(inner.center().x, inner.top() + 24.0 + icon / 2.0),
            Vec2::splat(icon),
        );
        paint_icon(ui, icon_rect, e, t, &self.icons);
        let mut y = icon_rect.bottom() + 18.0;
        let name = theme::galley(
            ui,
            &e.display_name,
            FontId::new(t.font + 1.0, crate::fonts::semibold()),
            t.text,
            inner.width(),
        );
        ui.painter().galley(
            Pos2::new(inner.center().x - name.size().x / 2.0, y),
            name.clone(),
            t.text,
        );
        y += name.size().y + 14.0;
        let mut rows = vec![("Kind", e.type_label())];
        if let Some(size) = e.size {
            rows.push(("Size", format_size(size)));
        }
        if let Some(m) = e.modified {
            rows.push(("Modified", format_time(m)));
        }
        ui.painter()
            .hline(inner.x_range(), y - 6.0, Stroke::new(1.0, t.line));
        for (label, value) in rows {
            let font = FontId::proportional(t.small());
            let l = theme::galley(ui, label, font.clone(), t.muted, inner.width() * 0.35);
            let v = theme::galley(ui, &value, font, t.text, inner.width() * 0.62);
            let h = l.size().y.max(v.size().y);
            ui.painter().galley(Pos2::new(inner.left(), y), l, t.muted);
            ui.painter()
                .galley(Pos2::new(inner.right() - v.size().x, y), v, t.text);
            y += h + 6.0;
        }
    }
}

fn separator(ui: &Ui, rect: Rect, t: &Theme) {
    ui.painter().vline(
        rect.right(),
        rect.y_range().shrink(6.0),
        Stroke::new(1.0, t.line),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_lists_parents_outermost_first() {
        let c = chain(Path::new(r"C:\a\b"));
        assert_eq!(c, vec![PathBuf::from(r"C:\"), PathBuf::from(r"C:\a")]);
        assert!(chain(Path::new(r"C:\")).is_empty());
    }

    #[test]
    fn geometry_keeps_current_and_preview_columns() {
        assert_eq!(geometry(900.0, 3, 5), (1, 300.0));
        assert_eq!(geometry(900.0, 3, 0), (0, 300.0));
        assert_eq!(geometry(1200.0, 6, 2), (2, 200.0));
        assert_eq!(geometry(800.0, 2, 4), (0, 400.0));
    }
}
