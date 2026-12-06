//! Sidebar tree: rows with indent guides and expand chevrons, plus lazily loaded subfolders so
//! drives, distros and pinned folders can be browsed like Explorer's navigation pane.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    thread,
};

use eframe::egui::{FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::{
    app::{App, Msg},
    theme::{self, Theme, glyph},
};

/// Horizontal step per tree level.
const INDENT: f32 = 14.0;
/// Deeper levels stop indenting so names stay readable.
const MAX_INDENT_LEVELS: usize = 8;

#[derive(Default)]
pub(crate) struct NavTree {
    /// Expanded rows, keyed by section + path (a folder can be in Favorites and under its drive).
    open: HashSet<String>,
    /// Subfolders per folder; `None` while loading.
    children: HashMap<PathBuf, Option<Vec<PathBuf>>>,
    /// Folders found expanded without cached children while drawing; loaded after the frame.
    wanted: std::cell::RefCell<Vec<PathBuf>>,
    /// The folder last revealed, so the tree expands to each new location once.
    revealed: Option<PathBuf>,
    /// Scroll the current row into view on the next frame.
    pub(crate) scroll_pending: std::cell::Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expand {
    Leaf,
    Closed,
    Open,
}

pub(crate) fn key(section: &str, path: &Path) -> String {
    format!("{section}|{}", path.display())
}

impl NavTree {
    /// This PC starts expanded so drives show as its children.
    pub(crate) fn new() -> Self {
        let mut t = Self::default();
        t.set_open(&key("pc", &lucis_rover_core::path::this_pc()), true);
        t
    }

    pub(crate) fn request(&self, path: &Path) {
        let mut w = self.wanted.borrow_mut();
        if !w.iter().any(|p| p == path) {
            w.push(path.to_path_buf());
        }
    }

    pub(crate) fn take_wanted(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.wanted.borrow_mut())
    }

    pub(crate) fn is_open(&self, key: &str) -> bool {
        self.open.contains(key)
    }

    /// Expansion state for a folder row: a leaf once we know it has no subfolders.
    pub(crate) fn folder_state(&self, key: &str, path: &Path) -> Expand {
        match self.children.get(path) {
            Some(Some(c)) if c.is_empty() => Expand::Leaf,
            _ if self.is_open(key) => Expand::Open,
            _ => Expand::Closed,
        }
    }

    pub(crate) fn children(&self, path: &Path) -> Option<&[PathBuf]> {
        self.children.get(path).and_then(|c| c.as_deref())
    }

    pub(crate) fn loading(&self, path: &Path) -> bool {
        matches!(self.children.get(path), Some(None))
    }

    pub(crate) fn set_children(&mut self, path: PathBuf, children: Vec<PathBuf>) {
        self.children.insert(path, Some(children));
    }

    /// Forgets cached subfolders, e.g. after the hidden-files setting changes.
    pub(crate) fn invalidate(&mut self) {
        self.children.clear();
    }

    pub(crate) fn set_open(&mut self, key: &str, open: bool) {
        if open {
            self.open.insert(key.to_owned());
        } else {
            self.open.remove(key);
        }
    }

    /// Expands This PC down to a newly visited local folder (like Explorer's "expand to open
    /// folder"); other locations and repeat visits leave the tree alone.
    pub(crate) fn reveal(&mut self, current: Option<&Path>) {
        if self.revealed.as_deref() == current {
            return;
        }
        self.revealed = current.map(Path::to_path_buf);
        self.scroll_pending.set(false);
        let Some(cur) = current else { return };
        let s = cur.to_string_lossy();
        if s.starts_with(r"\\") || lucis_rover_core::path::is_page(cur) {
            return;
        }
        self.set_open(&key("pc", &lucis_rover_core::path::this_pc()), true);
        for a in cur.ancestors().skip(1) {
            self.set_open(&key("pc", a), true);
        }
        self.scroll_pending.set(true);
    }
}

/// A tree row. Returns the row response and whether the chevron was clicked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tree_row(
    ui: &mut Ui,
    depth: usize,
    g: char,
    label: &str,
    active: bool,
    badge: Option<&str>,
    expand: Expand,
    folder_icon: bool,
) -> (Response, bool) {
    let t = Theme::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), t.side_row), Sense::click());
    crate::accessibility::set_node(
        ui,
        resp.id,
        egui::accesskit::Role::TreeItem,
        label,
        Some(active),
        (expand != Expand::Leaf).then_some(expand == Expand::Open),
    );
    let levels = depth.min(MAX_INDENT_LEVELS);
    let indent = rect.left() + 2.0 + levels as f32 * INDENT;
    let chevron = Rect::from_center_size(
        Pos2::new(indent + 8.0, rect.center().y),
        Vec2::new(16.0, t.side_row),
    );
    let painter = ui.painter();
    if active && t.liquid.is_some() {
        theme::gloss_fill(painter, rect, t.round(5.0, rect.height()), t.selected, &t);
    } else if active {
        theme::gloss_fill(painter, rect, 5.0, t.accent_soft, &t);
        let bar = Rect::from_center_size(
            Pos2::new(rect.left() + 1.5, rect.center().y),
            Vec2::new(3.0, 17.0),
        );
        painter.rect_filled(bar, 2, t.accent);
    } else {
        theme::hover_fill(ui, rect, &resp, &t, 5);
    }
    // Indent guides under each ancestor's chevron; rows are 1 px apart, so extend to touch.
    for k in 0..levels {
        let x = (rect.left() + 2.0 + k as f32 * INDENT + 8.0).round() + 0.5;
        ui.painter().vline(
            x,
            rect.top() - 1.0..=rect.bottom(),
            Stroke::new(1.0, t.line),
        );
    }
    let mut toggled = false;
    if expand != Expand::Leaf {
        let cr = ui.interact(chevron, resp.id.with("chevron"), Sense::click());
        crate::accessibility::set_node(
            ui,
            cr.id,
            egui::accesskit::Role::DisclosureTriangle,
            format!(
                "{} {label}",
                if expand == Expand::Open {
                    "Collapse"
                } else {
                    "Expand"
                }
            ),
            None,
            Some(expand == Expand::Open),
        );
        let color = if cr.hovered() { t.text } else { t.faint };
        theme::paint_glyph(
            ui,
            chevron.center(),
            if expand == Expand::Open {
                glyph::CHEVRON_DOWN
            } else {
                glyph::CHEVRON_RIGHT
            },
            8.0,
            color,
        );
        toggled = cr.clicked();
    }
    let (fg, ic) = if active {
        (t.accent, t.accent)
    } else if folder_icon {
        (t.text, t.folder)
    } else {
        (t.text, t.muted)
    };
    theme::paint_glyph(
        ui,
        Pos2::new(indent + 26.0, rect.center().y),
        g,
        if depth == 0 { 16.0 } else { 15.0 },
        ic,
    );
    let mut right = rect.right() - 10.0;
    if let Some(b) = badge {
        let bg = theme::galley(ui, b, FontId::proportional(t.small() - 0.5), t.muted, 90.0);
        right -= bg.size().x;
        let pos = Pos2::new(right, rect.center().y - bg.size().y / 2.0);
        ui.painter().galley(pos, bg, t.muted);
        right -= 8.0;
    }
    let text_rect = Rect::from_x_y_ranges(indent + 42.0..=right, rect.y_range());
    let elided = theme::paint_text(
        ui,
        text_rect,
        label,
        FontId::proportional(t.font - 0.5),
        fg,
        false,
    );
    let resp = if elided {
        resp.on_hover_text(label)
    } else {
        resp
    };
    (resp, toggled)
}

/// Left edge of a row's label at `depth`, for things drawn under a row (capacity bars).
pub(crate) fn label_indent(depth: usize) -> f32 {
    2.0 + depth.min(MAX_INDENT_LEVELS) as f32 * INDENT + 42.0
}

impl App {
    /// Expands or collapses a row; expanding a folder (re)loads its subfolders.
    pub(crate) fn toggle_tree(&mut self, key: String, path: Option<PathBuf>) {
        let open = !self.tree.is_open(&key);
        self.tree.set_open(&key, open);
        if open && let Some(p) = path {
            self.load_tree_children(p);
        }
    }

    pub(crate) fn load_tree_children(&mut self, path: PathBuf) {
        if self.tree.loading(&path) {
            return;
        }
        if !self.tree.children.contains_key(&path) {
            self.tree.children.insert(path.clone(), None);
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let (hidden, protected) = (self.settings.show_hidden, self.settings.show_protected);
        thread::spawn(move || {
            let dirs = subfolders(&path, hidden, protected);
            if tx.send(Msg::TreeChildren(path, dirs)).is_ok() {
                ctx.request_repaint();
            }
        });
    }
}

fn subfolders(path: &Path, show_hidden: bool, show_protected: bool) -> Vec<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    let Ok(rd) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let is_dir = meta.is_dir() || (meta.is_symlink() && e.path().is_dir());
            if !is_dir {
                return None;
            }
            let attrs = meta.file_attributes();
            if attrs & HIDDEN != 0 && !show_hidden {
                return None;
            }
            if attrs & (HIDDEN | SYSTEM) == HIDDEN | SYSTEM && !show_protected {
                return None;
            }
            Some(e.path())
        })
        .collect();
    out.sort_by(|a, b| {
        let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
        lucis_rover_core::sort::natural_cmp(
            &name(a).unwrap_or_default(),
            &name(b).unwrap_or_default(),
        )
    });
    out
}
