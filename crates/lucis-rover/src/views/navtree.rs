//! Sidebar tree: rows with indent guides and expand chevrons, plus lazily loaded subfolders so
//! drives, distros and pinned folders can be browsed like Explorer's navigation pane.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use eframe::egui::{FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
use lucis_rover_core::path::plain_path;

use crate::{
    app::App,
    services::{
        listing_changes::PaneListing, operation_changes::Changes, tree_children::ChildCache,
        wake::Wake,
    },
    theme::{self, Theme, glyph},
    ui::repaint::wake,
};

/// Horizontal step per tree level.
const INDENT: f32 = 14.0;
/// Deeper levels stop indenting so names stay readable.
const MAX_INDENT_LEVELS: usize = 8;

#[derive(Default)]
pub(crate) struct NavTree {
    /// Expanded rows, keyed by section + path (a folder can be in Favorites and under its drive).
    open: HashSet<ExpansionKey>,
    children: ChildCache,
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

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ExpansionKey {
    section: String,
    path: PathBuf,
}

pub(crate) fn key(section: &str, path: &Path) -> ExpansionKey {
    ExpansionKey {
        section: section.to_owned(),
        path: plain_path(path.to_path_buf()),
    }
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

    pub(crate) fn is_open(&self, key: &ExpansionKey) -> bool {
        self.open.contains(key)
    }

    /// Expansion state for a folder row: a leaf once we know it has no subfolders.
    pub(crate) fn folder_state(&self, key: &ExpansionKey, path: &Path) -> Expand {
        match self.children.children(path) {
            Some(c) if c.is_empty() && self.children.error(path).is_none() => Expand::Leaf,
            _ if self.is_open(key) => Expand::Open,
            _ => Expand::Closed,
        }
    }

    pub(crate) fn children(&self, path: &Path) -> Option<&[PathBuf]> {
        self.children.children(path)
    }

    pub(crate) fn loading(&self, path: &Path) -> bool {
        self.children.loading(path)
    }

    pub(crate) fn error(&self, path: &Path) -> Option<&str> {
        self.children.error(path)
    }

    /// Forgets cached subfolders, e.g. after the hidden-files setting changes.
    pub(crate) fn invalidate(&mut self) {
        self.children.invalidate();
    }

    pub(crate) fn invalidate_related(&mut self, changes: &Changes) {
        self.children.invalidate_related(changes);
    }

    pub(crate) fn begin_frame<'a>(
        &mut self,
        panes: impl IntoIterator<Item = &'a PaneListing>,
        show_hidden: bool,
        show_protected: bool,
        wake: &Wake,
    ) -> Vec<String> {
        self.children
            .begin_frame(panes, show_hidden, show_protected, wake)
    }

    pub(crate) fn set_open(&mut self, key: &ExpansionKey, open: bool) {
        if open {
            self.open.insert(key.clone());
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
        let cur = plain_path(cur.to_path_buf());
        if cur.as_os_str().as_encoded_bytes().starts_with(b"\\\\")
            || lucis_rover_core::path::is_page(&cur)
        {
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
    if crate::ui::widgets::rail(ui.ctx()) {
        // Collapsed sidebar: the icon alone, centred; the label becomes the tooltip.
        let ic = if active {
            t.accent
        } else if folder_icon {
            t.folder
        } else {
            t.muted
        };
        theme::paint_glyph(ui, rect.center(), g, 16.0, ic);
        crate::ui::widgets::rail_tip(&resp, label);
        return (resp, false);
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
    pub(crate) fn toggle_tree(&mut self, key: ExpansionKey, path: Option<PathBuf>) {
        let open = !self.services.tree.is_open(&key);
        self.services.tree.set_open(&key, open);
        if open && let Some(p) = path {
            self.load_tree_children(p);
        }
    }

    pub(crate) fn load_tree_children(&mut self, path: PathBuf) {
        if let Err(error) = self.services.tree.children.request(
            path,
            self.preferences.settings.show_hidden,
            self.preferences.settings.show_protected,
            &wake(&self.ctx),
        ) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_tree_children(&mut self) {
        let errors = self.services.tree.children.poll();
        if !errors.is_empty() {
            self.notify(errors.join("\n"));
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn native_tree_expansion_keys_do_not_merge_display_aliases() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let paths = [0xd800, 0xd801, 0xfffd]
            .map(|unit| Path::new(r"C:\tree").join(OsString::from_wide(&[unit])));
        assert_eq!(paths[0].to_string_lossy(), paths[2].to_string_lossy());
        let mut tree = NavTree::new();
        let first = key("pc", &paths[0]);
        tree.set_open(&first, true);
        assert!(matches!(tree.folder_state(&first, &paths[0]), Expand::Open));
        for path in &paths[1..] {
            assert!(
                matches!(tree.folder_state(&key("pc", path), path), Expand::Closed),
                "a different native folder inherited the first folder's expansion"
            );
        }
        let favorite = key("fav", &paths[0]);
        tree.set_open(&favorite, true);
        tree.set_open(&first, false);
        assert!(matches!(
            tree.folder_state(&first, &paths[0]),
            Expand::Closed
        ));
        assert!(matches!(
            tree.folder_state(&favorite, &paths[0]),
            Expand::Open
        ));
    }

    #[test]
    fn verbatim_local_navigation_reveals_its_plain_tree_ancestors() {
        let folder = Path::new(r"C:\tree\parent\current");
        let extended = Path::new(r"\\?\C:\tree\parent\current");
        let mut tree = NavTree::new();
        tree.reveal(Some(extended));
        assert!(tree.scroll_pending.get());
        for (parent, extended_parent) in
            folder.ancestors().skip(1).zip(extended.ancestors().skip(1))
        {
            assert!(
                tree.is_open(&key("pc", parent)),
                "missing {}",
                parent.display()
            );
            assert!(tree.is_open(&key("pc", extended_parent)));
        }
        tree.reveal(Some(Path::new(r"\\server\share\current")));
        assert!(!tree.scroll_pending.get());
    }
}
