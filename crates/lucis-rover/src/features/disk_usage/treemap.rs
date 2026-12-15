//! Treemap layout, cache and painting.

use super::{
    state::ext_of,
    view::{Act, DiskUsage, context_menu},
};
use crate::theme::{Theme, file_type_color};
use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::du::{self, Kind, Node};

/// Folders deeper than this below the zoomed-in one are drawn as one block.
pub(super) const MAX_DEPTH: usize = 8;

/// Cells smaller than this (in points²) aren't split further.
pub(super) const MIN_AREA: f32 = 24.0;

pub(super) const HEADER: f32 = 15.0;

/// One rectangle of the treemap: the node at `path` (from the scan root).
pub(super) struct Cell {
    pub(super) rect: Rect,
    pub(super) path: Vec<usize>,
    pub(super) depth: usize,
    pub(super) kind: Kind,
    pub(super) color: Color32,
    /// Folder name shown in its header strip, if there's room.
    pub(super) header: Option<String>,
}

impl DiskUsage {
    pub(super) fn layout(&mut self, area: Rect, t: &Theme) {
        let key = (self.state.focus.clone(), area.size(), self.state.version);
        if self.laid_out.as_ref() == Some(&key) {
            return;
        }
        self.cells.clear();
        if let Some(node) = self.state.focus_node() {
            let mut cells = Vec::new();
            lay(node, &self.state.focus, area, 0, t, &mut cells);
            self.cells = cells;
        }
        self.laid_out = Some(key);
    }
}

/// Lays out the children of `node` (at `path`) inside `area`, recursing into folders.
pub(super) fn lay(
    node: &Node,
    path: &[usize],
    area: Rect,
    depth: usize,
    t: &Theme,
    out: &mut Vec<Cell>,
) {
    let sizes: Vec<u64> = node.children.iter().map(|c| c.size).collect();
    let rects = du::squarify(
        &sizes,
        du::Rect {
            x: area.left(),
            y: area.top(),
            w: area.width(),
            h: area.height(),
        },
    );
    for (i, (child, r)) in node.children.iter().zip(rects).enumerate() {
        let rect = Rect::from_min_size(Pos2::new(r.x, r.y), Vec2::new(r.w, r.h));
        if rect.area() < 1.0 {
            continue;
        }
        let child_path = [path, &[i]].concat();
        let color = match child.kind {
            Kind::File => file_type_color(&ext_of(&child.name), t),
            Kind::Rest => t.line,
            Kind::Dir => t.surface,
        };
        let room = child.is_dir() && rect.width() > 60.0 && rect.height() > HEADER + 20.0;
        out.push(Cell {
            rect,
            path: child_path.clone(),
            depth,
            kind: child.kind,
            color,
            header: room.then(|| child.name.clone()),
        });
        if child.is_dir()
            && depth < MAX_DEPTH
            && rect.area() > MIN_AREA
            && !child.children.is_empty()
        {
            let top = if room { HEADER } else { 1.0 };
            let inner = Rect::from_min_max(
                rect.min + Vec2::new(1.0, top),
                rect.max - Vec2::new(1.0, 1.0),
            );
            if inner.width() > 2.0 && inner.height() > 2.0 {
                lay(child, &child_path, inner, depth + 1, t, out);
            }
        }
    }
}

pub(super) fn treemap(
    ui: &mut Ui,
    d: &mut DiskUsage,
    t: &Theme,
    show_recycle_bin_controls: bool,
    act: &mut Option<Act>,
    height: f32,
) {
    let (area, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    d.layout(area.shrink(1.0), t);
    let p = ui.painter_at(area);
    p.rect_filled(area, 4.0, t.surface_bg);
    let hover = r.hover_pos();
    // The deepest cell under the pointer is the one drawn last.
    let hovered = hover.and_then(|pos| d.cells.iter().rposition(|c| c.rect.contains(pos)));
    for (i, c) in d.cells.iter().enumerate() {
        let rect = c.rect;
        match c.kind {
            Kind::Dir => {
                let shade = 1.0 - (c.depth as f32 * 0.06).min(0.4);
                p.rect_filled(rect, 2.0, c.color.gamma_multiply(shade));
                p.rect_stroke(
                    rect,
                    2.0,
                    Stroke::new(1.0, t.line),
                    egui::StrokeKind::Inside,
                );
                if let Some(name) = &c.header {
                    let galley =
                        p.layout_no_wrap(name.clone(), FontId::proportional(t.small()), t.text);
                    let clip = Rect::from_min_size(
                        rect.min + Vec2::new(4.0, 1.0),
                        Vec2::new(rect.width() - 8.0, HEADER - 2.0),
                    );
                    p.with_clip_rect(clip).galley(clip.min, galley, t.text);
                }
            }
            Kind::File | Kind::Rest => {
                // A light top-left edge gives each block a little depth.
                p.rect_filled(rect.shrink(0.5), 1.0, c.color);
                if rect.width() > 4.0 && rect.height() > 4.0 {
                    p.line_segment(
                        [rect.left_top(), rect.right_top()],
                        Stroke::new(1.0, Color32::from_white_alpha(40)),
                    );
                    p.line_segment(
                        [rect.left_top(), rect.left_bottom()],
                        Stroke::new(1.0, Color32::from_white_alpha(40)),
                    );
                }
                if rect.width() > 70.0 && rect.height() > 18.0 {
                    let name = d
                        .state
                        .tree
                        .as_ref()
                        .and_then(|tr| tr.at(&c.path))
                        .map(|n| n.name.clone())
                        .unwrap_or_default();
                    let galley =
                        p.layout_no_wrap(name, FontId::proportional(t.small()), Color32::WHITE);
                    let clip = rect.shrink(3.0);
                    p.with_clip_rect(clip)
                        .galley(clip.min, galley, Color32::WHITE);
                }
            }
        }
        if Some(i) == hovered {
            p.rect_stroke(
                rect,
                2.0,
                Stroke::new(1.5, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
        }
        if d.state.selected.as_deref() == Some(&c.path) {
            p.rect_stroke(
                rect,
                2.0,
                Stroke::new(2.0, t.accent),
                egui::StrokeKind::Inside,
            );
        }
    }
    if let Some(i) = hovered {
        let path = d.cells[i].path.clone();
        let Some((name, size, files)) = d
            .state
            .tree
            .as_ref()
            .and_then(|tr| tr.at(&path))
            .map(|n| (n.name.clone(), n.size, n.files))
        else {
            return;
        };
        let full = d.state.path_of(&path);
        r.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(name).strong());
            if let Some(full) = &full {
                ui.label(RichText::new(full.display().to_string()).small());
            }
            ui.label(format!(
                "{} · {files} file{}",
                format_size(size),
                if files == 1 { "" } else { "s" }
            ));
        });
        if r.double_clicked() {
            // Zoom into the folder under the pointer (or the folder holding the file).
            let mut target = path.clone();
            while !target.is_empty()
                && !d
                    .state
                    .tree
                    .as_ref()
                    .and_then(|tr| tr.at(&target))
                    .is_some_and(Node::is_dir)
            {
                target.pop();
            }
            if target.len() > d.state.focus.len() {
                *act = Some(Act::Zoom(target));
            }
        } else if r.clicked() {
            *act = Some(Act::Select(path.clone()));
        } else if r.secondary_clicked() {
            d.state.menu = Some(path.clone());
            *act = Some(Act::Select(path));
        }
    }
    // The menu stays tied to the cell that was right-clicked, wherever the pointer goes.
    if let Some(path) = d.state.menu.clone()
        && let Some(n) = d.state.tree.as_ref().and_then(|tr| tr.at(&path))
    {
        context_menu(&r, d, &path, n, show_recycle_bin_controls, act);
    }
}
