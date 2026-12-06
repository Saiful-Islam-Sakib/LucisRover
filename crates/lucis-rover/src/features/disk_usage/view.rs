//! "Disk usage": scans a folder or drive in the background and shows where the space went, as a
//! sorted list next to a squarified treemap. Click to select, double-click a folder to zoom in,
//! right-click to open, show in the file list or recycle.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use egui::{
    Align, Align2, Color32, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::du::{self, Kind, Node, Progress};
use lucis_rover_ops::exec::Policy;
use lucis_rover_ops::step::Step;

use crate::app::App;
use crate::jobs::What;
use crate::theme::{self, Theme, file_type_color, glyph};
use crate::ui::widgets::ghost_button;

/// Folders deeper than this below the zoomed-in one are drawn as one block.
const MAX_DEPTH: usize = 8;
/// Cells smaller than this (in points²) aren't split further.
const MIN_AREA: f32 = 24.0;
const HEADER: f32 = 15.0;

struct Scan {
    progress: Arc<Progress>,
    result: Arc<Mutex<Option<Node>>>,
    started: Instant,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// One rectangle of the treemap: the node at `path` (from the scan root).
struct Cell {
    rect: Rect,
    path: Vec<usize>,
    depth: usize,
    kind: Kind,
    color: Color32,
    /// Folder name shown in its header strip, if there's room.
    header: Option<String>,
}

pub(crate) struct DiskUsage {
    root: PathBuf,
    scan: Option<Scan>,
    tree: Option<Node>,
    /// (took, stopped early, folders that couldn't be read)
    done: Option<(Duration, bool, u64)>,
    /// The folder being shown, as indices from the root.
    focus: Vec<usize>,
    selected: Option<Vec<usize>>,
    /// The treemap cell whose context menu is open.
    menu: Option<Vec<usize>>,
    cells: Vec<Cell>,
    /// What `cells` was laid out for: (focus, size of the area, tree version).
    laid_out: Option<(Vec<usize>, Vec2, u64)>,
    version: u64,
    /// Rings instead of rectangles.
    sunburst: bool,
    segs: Vec<Seg>,
    /// What `segs` was built for: (focus, tree version).
    segs_for: Option<(Vec<usize>, u64)>,
    /// What the sunburst's colours mean.
    color_by: ColorBy,
    /// Bytes per file category in the zoomed-in folder, for the legend.
    legend: Summary,
}

impl DiskUsage {
    fn new(root: PathBuf, sunburst: bool, color_by: ColorBy, ctx: &egui::Context) -> Self {
        let mut d = Self {
            root,
            scan: None,
            tree: None,
            done: None,
            focus: Vec::new(),
            selected: None,
            menu: None,
            cells: Vec::new(),
            laid_out: None,
            version: 0,
            sunburst,
            segs: Vec::new(),
            segs_for: None,
            color_by,
            legend: Summary::default(),
        };
        d.start(ctx);
        d
    }

    fn start(&mut self, ctx: &egui::Context) {
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, r, root, ctx) = (
            progress.clone(),
            result.clone(),
            self.root.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let tree = du::scan(&root, &p);
            *r.lock().expect("not poisoned") = Some(tree);
            ctx.request_repaint();
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
        });
        self.done = None;
    }

    fn stop(&mut self) {
        if let Some(scan) = &self.scan {
            scan.progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn poll(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        let Some(tree) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
        let p = &scan.progress;
        self.done = Some((
            scan.started.elapsed(),
            p.cancel.load(Ordering::Relaxed),
            p.errors.load(Ordering::Relaxed),
        ));
        self.tree = Some(tree);
        self.scan = None;
        self.focus.clear();
        self.selected = None;
        self.version += 1;
    }

    fn focus_node(&self) -> Option<&Node> {
        self.tree.as_ref()?.at(&self.focus)
    }

    fn path_of(&self, path: &[usize]) -> Option<PathBuf> {
        self.tree.as_ref()?.full_path(&self.root, path)
    }

    fn zoom(&mut self, path: Vec<usize>) {
        if self
            .tree
            .as_ref()
            .and_then(|t| t.at(&path))
            .is_some_and(Node::is_dir)
        {
            self.focus = path;
            self.selected = None;
        }
    }

    fn up(&mut self) {
        if let Some(i) = self.focus.pop() {
            self.selected = Some([self.focus.as_slice(), &[i]].concat());
        }
    }

    /// Takes deleted nodes out of the tree, deepest index first so the others stay valid.
    fn forget(&mut self, mut paths: Vec<Vec<usize>>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        paths.sort();
        for p in paths.iter().rev() {
            tree.remove(p);
        }
        self.selected = None;
        self.menu = None;
        // A removed or renumbered folder can't stay zoomed in.
        if tree.at(&self.focus).is_none_or(|n| !n.is_dir()) {
            self.focus.clear();
        }
        self.version += 1;
    }

    fn layout(&mut self, area: Rect, t: &Theme) {
        let key = (self.focus.clone(), area.size(), self.version);
        if self.laid_out.as_ref() == Some(&key) {
            return;
        }
        self.cells.clear();
        if let Some(node) = self.focus_node() {
            let mut cells = Vec::new();
            lay(node, &self.focus, area, 0, t, &mut cells);
            self.cells = cells;
        }
        self.laid_out = Some(key);
    }
}

fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Lays out the children of `node` (at `path`) inside `area`, recursing into folders.
fn lay(node: &Node, path: &[usize], area: Rect, depth: usize, t: &Theme, out: &mut Vec<Cell>) {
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

enum Act {
    Zoom(Vec<usize>),
    Up,
    Select(Vec<usize>),
    Reveal(PathBuf),
    Open(PathBuf),
    Trash(Vec<usize>),
    Rescan,
    Stop,
    Chart(bool),
    ColorBy(ColorBy),
}

impl App {
    /// Opens Disk usage for the selected folder on side `s`, or the folder it shows.
    pub(crate) fn open_disk_usage(&mut self, s: usize) {
        let root = self
            .pane(s)
            .selected_entries()
            .find(|e| e.is_dir)
            .map(|e| e.path.clone())
            .or_else(|| {
                self.pane(s)
                    .current()
                    .filter(|p| p.is_dir())
                    .map(Path::to_path_buf)
            });
        match root {
            Some(root) => self.disk_usage_for(root),
            None => self.notify("Open a folder or drive to see what's using its space."),
        }
    }

    pub(crate) fn disk_usage_for(&mut self, root: PathBuf) {
        self.disk_usage = Some(DiskUsage::new(
            root,
            self.settings.disk_usage_sunburst,
            self.settings.disk_usage_color,
            &self.ctx,
        ));
    }

    pub(crate) fn disk_usage_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.disk_usage else {
            return;
        };
        d.poll();
        if d.scan.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let mut open = true;
        let mut act = None;
        egui::Window::new("Disk usage")
            .id(Id::unique("disk-usage"))
            .open(&mut open)
            .default_size([1100.0, 700.0])
            .min_size([640.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| body(ui, d, &t, &mut act));
        if !open {
            self.disk_usage = None;
            return;
        }
        let Some(act) = act else {
            return;
        };
        let Some(d) = &mut self.disk_usage else {
            return;
        };
        match act {
            Act::Zoom(p) => d.zoom(p),
            Act::Up => d.up(),
            Act::Select(p) => d.selected = Some(p),
            Act::Rescan => d.start(ctx),
            Act::Stop => d.stop(),
            Act::Chart(sunburst) => {
                d.sunburst = sunburst;
                d.menu = None;
                self.settings.disk_usage_sunburst = sunburst;
            }
            Act::ColorBy(c) => {
                d.color_by = c;
                self.settings.disk_usage_color = c;
            }
            Act::Open(path) => self.open_files(vec![path]),
            Act::Reveal(path) => {
                let s = self.active;
                self.sides[s].address = None;
                if path.is_dir() {
                    self.open_folder(s, path);
                } else if let Some(dir) = path.parent() {
                    self.pane_mut(s)
                        .navigate_selecting(dir.to_path_buf(), path.clone());
                }
            }
            Act::Trash(p) => {
                if let Some(path) = d.path_of(&p) {
                    d.forget(vec![p]);
                    self.start_steps(
                        What::Trash(vec![path.clone()]),
                        vec![Step::Trash(vec![path])],
                        Policy::Skip,
                    );
                }
            }
        }
    }
}

fn body(ui: &mut Ui, d: &mut DiskUsage, t: &Theme, act: &mut Option<Act>) {
    toolbar(ui, d, t, act);
    ui.add_space(6.0);
    if let Some(scan) = &d.scan {
        scanning(ui, scan, t);
        return;
    }
    let Some(focus) = d.focus_node() else {
        return;
    };
    let focus_size = focus.size;
    // The window sizes itself to its content, so ask for a useful height.
    let size = Vec2::new(ui.available_width(), ui.available_height().max(520.0));
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Min), |ui| {
        let list_w = (size.x * 0.32).clamp(240.0, 380.0);
        ui.allocate_ui_with_layout(
            Vec2::new(list_w, size.y),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(list_w, size.y));
                list(ui, d, focus_size, t, act);
            },
        );
        ui.separator();
        if d.sunburst {
            sunburst(ui, d, t, act, size.y);
        } else {
            treemap(ui, d, t, act, size.y);
        }
    });
}

fn toolbar(ui: &mut Ui, d: &DiskUsage, t: &Theme, act: &mut Option<Act>) {
    ui.horizontal(|ui| {
        let up = ui.add_enabled_ui(!d.focus.is_empty(), |ui| {
            ghost_button(ui, t, Some(glyph::UP), "Up", false)
        });
        if up.inner.on_hover_text("Up one folder").clicked() {
            *act = Some(Act::Up);
        }
        // Breadcrumb: root › a › b
        let root_name = d.root.display().to_string();
        if ui.link(RichText::new(root_name).strong()).clicked() {
            *act = Some(Act::Zoom(Vec::new()));
        }
        if let Some(tree) = &d.tree {
            let mut n = tree;
            for (k, &i) in d.focus.iter().enumerate() {
                let Some(c) = n.children.get(i) else { break };
                n = c;
                ui.label(RichText::new("›").color(t.muted));
                if ui.link(&n.name).clicked() {
                    *act = Some(Act::Zoom(d.focus[..=k].to_vec()));
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if d.tree.is_some() && d.scan.is_none() {
                if d.sunburst {
                    let mut c = d.color_by;
                    egui::ComboBox::from_id_salt("du-color-by")
                        .selected_text(format!("Color by {}", c.label()))
                        .show_ui(ui, |ui| {
                            for o in ColorBy::ALL {
                                ui.selectable_value(&mut c, o, o.label())
                                    .on_hover_text(o.hint());
                            }
                        });
                    if c != d.color_by {
                        *act = Some(Act::ColorBy(c));
                    }
                }
                if ui.selectable_label(d.sunburst, "Sunburst").clicked() && !d.sunburst {
                    *act = Some(Act::Chart(true));
                }
                if ui.selectable_label(!d.sunburst, "Treemap").clicked() && d.sunburst {
                    *act = Some(Act::Chart(false));
                }
                ui.separator();
            }
            if d.scan.is_some() {
                if ghost_button(ui, t, None, "Stop", false).clicked() {
                    *act = Some(Act::Stop);
                }
            } else if ghost_button(ui, t, Some(glyph::REFRESH), "Scan again", false).clicked() {
                *act = Some(Act::Rescan);
            }
            if let (Some(node), Some((took, stopped, errors))) = (d.focus_node(), d.done) {
                let mut s = format!(
                    "{} in {} files · {:.1} s",
                    format_size(node.size),
                    node.files,
                    took.as_secs_f32()
                );
                if stopped {
                    s.push_str(" · stopped early, totals are partial");
                }
                if errors > 0 {
                    s.push_str(&format!(" · {errors} folder(s) couldn't be read"));
                }
                ui.label(RichText::new(s).color(t.muted));
            }
        });
    });
}

fn scanning(ui: &mut Ui, scan: &Scan, t: &Theme) {
    let p = &scan.progress;
    let current = p
        .current
        .lock()
        .map(|c| c.display().to_string())
        .unwrap_or_default();
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new());
            ui.label(
                RichText::new(format!(
                    "Scanning… {} in {} files, {} folders",
                    format_size(p.bytes.load(Ordering::Relaxed)),
                    p.files.load(Ordering::Relaxed),
                    p.dirs.load(Ordering::Relaxed)
                ))
                .color(t.text),
            );
        });
        ui.add_space(8.0);
        ui.add(
            egui::ProgressBar::new(0.0)
                .desired_width(460.0)
                .fill(t.accent)
                .animate(true),
        );
        ui.add_space(6.0);
        ui.label(RichText::new(current).small().color(t.muted));
    });
}

fn list(ui: &mut Ui, d: &DiskUsage, total: u64, t: &Theme, act: &mut Option<Act>) {
    let Some(focus) = d.focus_node() else {
        return;
    };
    let row_h = 34.0;
    egui::ScrollArea::vertical()
        .id_salt("du-list")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, focus.children.len(), |ui, range| {
            for i in range {
                let c = &focus.children[i];
                let path = [d.focus.as_slice(), &[i]].concat();
                let selected = d.selected.as_ref() == Some(&path);
                let (rect, r) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                let p = ui.painter();
                if selected {
                    p.rect_filled(rect, 4.0, t.accent_soft);
                } else if r.hovered() {
                    p.rect_filled(rect, 4.0, t.line.gamma_multiply(0.5));
                }
                let icon = match c.kind {
                    Kind::Dir => "📁",
                    Kind::File => "📄",
                    Kind::Rest => "⋯",
                };
                let frac = if total > 0 {
                    c.size as f32 / total as f32
                } else {
                    0.0
                };
                let text_y = rect.top() + 11.0;
                p.text(
                    Pos2::new(rect.left() + 6.0, text_y),
                    Align2::LEFT_CENTER,
                    format!("{icon} {}", c.name),
                    FontId::proportional(t.label()),
                    t.text,
                );
                p.text(
                    Pos2::new(rect.right() - 6.0, text_y),
                    Align2::RIGHT_CENTER,
                    format!("{}  {:>5.1}%", format_size(c.size), frac * 100.0),
                    FontId::proportional(t.small()),
                    t.muted,
                );
                let bar = Rect::from_min_size(
                    Pos2::new(rect.left() + 6.0, rect.bottom() - 9.0),
                    Vec2::new(rect.width() - 12.0, 4.0),
                );
                p.rect_filled(bar, 2.0, t.line);
                let mut fill = bar;
                fill.set_width(bar.width() * frac.clamp(0.0, 1.0));
                let color = match c.kind {
                    Kind::File => file_type_color(&ext_of(&c.name), t),
                    _ => t.accent,
                };
                p.rect_filled(fill, 2.0, color);
                if r.double_clicked() && c.is_dir() {
                    *act = Some(Act::Zoom(path.clone()));
                } else if r.clicked() {
                    *act = Some(Act::Select(path.clone()));
                }
                context_menu(&r, d, &path, c, act);
            }
        });
}

fn context_menu(
    r: &egui::Response,
    d: &DiskUsage,
    path: &[usize],
    node: &Node,
    act: &mut Option<Act>,
) {
    let Some(full) = d.path_of(path) else {
        return;
    };
    r.context_menu(|ui| {
        if node.is_dir() && ui.button("Zoom in").clicked() {
            *act = Some(Act::Zoom(path.to_vec()));
            ui.close();
        }
        if ui.button("Open").clicked() {
            *act = Some(Act::Open(full.clone()));
            ui.close();
        }
        if ui.button("Show in file list").clicked() {
            *act = Some(Act::Reveal(full.clone()));
            ui.close();
        }
        ui.separator();
        if ui
            .button(format!("Move to Recycle Bin ({})", format_size(node.size)))
            .clicked()
        {
            *act = Some(Act::Trash(path.to_vec()));
            ui.close();
        }
    });
}

fn treemap(ui: &mut Ui, d: &mut DiskUsage, t: &Theme, act: &mut Option<Act>, height: f32) {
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
        if d.selected.as_deref() == Some(&c.path) {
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
            .tree
            .as_ref()
            .and_then(|tr| tr.at(&path))
            .map(|n| (n.name.clone(), n.size, n.files))
        else {
            return;
        };
        let full = d.path_of(&path);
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
                    .tree
                    .as_ref()
                    .and_then(|tr| tr.at(&target))
                    .is_some_and(Node::is_dir)
            {
                target.pop();
            }
            if target.len() > d.focus.len() {
                *act = Some(Act::Zoom(target));
            }
        } else if r.clicked() {
            *act = Some(Act::Select(path.clone()));
        } else if r.secondary_clicked() {
            d.menu = Some(path.clone());
            *act = Some(Act::Select(path));
        }
    }
    // The menu stays tied to the cell that was right-clicked, wherever the pointer goes.
    if let Some(path) = d.menu.clone()
        && let Some(n) = d.tree.as_ref().and_then(|tr| tr.at(&path))
    {
        context_menu(&r, d, &path, n, act);
    }
}

/// Folders this many levels below the zoomed-in one fill the sunburst; deeper ones aren't drawn.
const RINGS: usize = 6;
/// Slices thinner than this (radians) are left out, with everything inside them.
const MIN_SWEEP: f32 = 0.004;

/// One slice of the sunburst: the node at `path`, in ring `depth` (1 = innermost), from angle
/// `a0` to `a1` (radians clockwise from 12 o'clock).
struct Seg {
    path: Vec<usize>,
    depth: usize,
    a0: f32,
    a1: f32,
    /// Main file category below this slice and its share of the bytes.
    cat: Cat,
    cat_share: f32,
    /// Newest modification time below this slice.
    newest: Option<SystemTime>,
    /// Share of the zoomed-in folder's size.
    share: f32,
}

fn segs(
    node: &Node,
    path: &[usize],
    a0: f32,
    a1: f32,
    depth: usize,
    total: u64,
    out: &mut Vec<Seg>,
) {
    if node.size == 0 {
        return;
    }
    let mut a = a0;
    for (i, c) in node.children.iter().enumerate() {
        let sweep = (a1 - a0) * (c.size as f64 / node.size as f64) as f32;
        if sweep >= MIN_SWEEP {
            let p = [path, &[i]].concat();
            if c.is_dir() && depth < RINGS {
                segs(c, &p, a, a + sweep, depth + 1, total, out);
            }
            let mut sum = Summary::default();
            sum.add(c);
            let (cat, cat_share) = sum.main();
            out.push(Seg {
                path: p,
                depth,
                a0: a,
                a1: a + sweep,
                cat,
                cat_share,
                newest: sum.newest,
                share: (c.size as f64 / total.max(1) as f64) as f32,
            });
        }
        a += sweep;
    }
}

/// What the sunburst's colours show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum ColorBy {
    #[default]
    Type,
    Size,
    Age,
}

impl ColorBy {
    const ALL: [ColorBy; 3] = [ColorBy::Type, ColorBy::Size, ColorBy::Age];

    fn label(self) -> &'static str {
        match self {
            ColorBy::Type => "file type",
            ColorBy::Size => "size",
            ColorBy::Age => "age",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            ColorBy::Type => "What kind of files take the space: videos, photos, archives…",
            ColorBy::Size => "Hot colours for the biggest share of this folder",
            ColorBy::Age => "When the newest file inside was changed; red = untouched for years",
        }
    }
}

/// File categories, by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cat {
    Video,
    Images,
    Audio,
    Documents,
    Archives,
    DiskImages,
    Code,
    Apps,
    Other,
}

const CATS: [Cat; 9] = [
    Cat::Video,
    Cat::Images,
    Cat::Audio,
    Cat::Documents,
    Cat::Archives,
    Cat::DiskImages,
    Cat::Code,
    Cat::Apps,
    Cat::Other,
];

impl Cat {
    fn of(ext: &str) -> Cat {
        match ext {
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "flv" | "mpg" | "mpeg"
            | "ts" | "m2ts" | "3gp" => Cat::Video,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" | "heif"
            | "tif" | "tiff" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" | "avif" => {
                Cat::Images
            }
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma" | "opus" | "aiff" => Cat::Audio,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "rtf" | "txt" | "md" | "csv" | "epub" | "one" | "pst" | "ost" => Cat::Documents,
            "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "cab" | "lz"
            | "lzma" => Cat::Archives,
            "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "qcow2" | "wim" | "esd" => {
                Cat::DiskImages
            }
            "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "tsx" | "jsx" | "py" | "go"
            | "java" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1"
            | "bat" | "cmd" | "sql" | "rlib" | "rmeta" | "o" | "obj" | "pdb" | "lib" | "a"
            | "class" | "jar" | "pyc" => Cat::Code,
            "exe" | "msi" | "dll" | "sys" | "appx" | "msix" | "apk" | "so" => Cat::Apps,
            _ => Cat::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Cat::Video => "Video",
            Cat::Images => "Images",
            Cat::Audio => "Audio",
            Cat::Documents => "Documents",
            Cat::Archives => "Archives",
            Cat::DiskImages => "Disk images",
            Cat::Code => "Code and builds",
            Cat::Apps => "Programs",
            Cat::Other => "Other",
        }
    }

    fn color(self) -> Color32 {
        let v = match self {
            Cat::Video => 0xE5534B,
            Cat::Images => 0x3FB950,
            Cat::Audio => 0xDB61A2,
            Cat::Documents => 0x4C9AFF,
            Cat::Archives => 0xA371F7,
            Cat::DiskImages => 0xF0883E,
            Cat::Code => 0x2DB5A8,
            Cat::Apps => 0xD4A72C,
            Cat::Other => 0x8B949E,
        };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
}

/// Bytes per category and the newest change below a node.
#[derive(Debug, Clone, Default, PartialEq)]
struct Summary {
    bytes: [u64; 9],
    newest: Option<SystemTime>,
}

impl Summary {
    fn add(&mut self, n: &Node) {
        match n.kind {
            Kind::Dir => {
                for c in &n.children {
                    self.add(c);
                }
                if self.newest.is_none() {
                    self.newest = n.modified;
                }
            }
            Kind::File | Kind::Rest => {
                let cat = if n.kind == Kind::File {
                    Cat::of(&ext_of(&n.name))
                } else {
                    Cat::Other
                };
                self.bytes[CATS.iter().position(|c| *c == cat).unwrap_or(8)] += n.size;
                if n.modified > self.newest {
                    self.newest = n.modified;
                }
            }
        }
    }

    /// The category with the most bytes and its share.
    fn main(&self) -> (Cat, f32) {
        let total: u64 = self.bytes.iter().sum();
        let (i, b) = self
            .bytes
            .iter()
            .enumerate()
            .max_by_key(|(_, b)| **b)
            .unwrap_or((8, &0));
        (
            CATS[i],
            if total == 0 {
                1.0
            } else {
                *b as f32 / total as f32
            },
        )
    }
}

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Blue (a sliver of this folder) → red (a fifth or more), on a log scale.
fn heat(share: f32) -> Color32 {
    const STOPS: [u32; 5] = [0x388BFD, 0x2DB5A8, 0xD4A72C, 0xF0883E, 0xE5534B];
    let pc = (share * 100.0).max(0.1);
    let x = ((pc.log10() + 1.0) / (20f32.log10() + 1.0)).clamp(0.0, 1.0);
    let f = x * (STOPS.len() - 1) as f32;
    let i = (f as usize).min(STOPS.len() - 2);
    theme::mix(rgb(STOPS[i]), rgb(STOPS[i + 1]), f - i as f32)
}

const AGES: [(u64, &str, u32); 5] = [
    (7, "Changed this week", 0x3FB950),
    (31, "Changed this month", 0x8DD06A),
    (365, "Changed this year", 0xD4A72C),
    (3 * 365, "Changed 1–3 years ago", 0xF0883E),
    (u64::MAX, "Untouched for 3+ years", 0xE5534B),
];

fn age_days(t: Option<SystemTime>) -> Option<u64> {
    let t = t?;
    Some(
        SystemTime::now()
            .duration_since(t)
            .map_or(0, |d| d.as_secs() / 86_400),
    )
}

fn age_color(t: Option<SystemTime>) -> Color32 {
    match age_days(t) {
        Some(d) => rgb(AGES
            .iter()
            .find(|(max, ..)| d < *max)
            .map_or(0xE5534B, |a| a.2)),
        None => rgb(0x8B949E),
    }
}

fn age_text(t: Option<SystemTime>) -> String {
    match age_days(t) {
        None => "unknown".into(),
        Some(0) => "today".into(),
        Some(1) => "yesterday".into(),
        Some(d) if d < 60 => format!("{d} days ago"),
        Some(d) if d < 730 => format!("{} months ago", d / 30),
        Some(d) => format!("{} years ago", d / 365),
    }
}

/// Darker towards the outside so the rings stay apart.
fn shade(c: Color32, depth: usize) -> Color32 {
    let f = (1.0 - 0.07 * (depth as f32 - 1.0)).max(0.62);
    let m = |v: u8| (v as f32 * f) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

fn seg_color(s: &Seg, by: ColorBy, t: &Theme) -> Color32 {
    let c = match by {
        ColorBy::Type => {
            let c = s.cat.color();
            // Mixed folders fade towards grey: the stronger the colour, the purer the content.
            let mixed = ((0.6 - s.cat_share) / 0.6).clamp(0.0, 1.0) * 0.75;
            theme::mix(c, t.muted, mixed)
        }
        ColorBy::Size => heat(s.share),
        ColorBy::Age => age_color(s.newest),
    };
    shade(c, s.depth)
}

/// Swatches explaining the colours, top-left of the chart.
fn legend(p: &egui::Painter, area: Rect, d: &DiskUsage, t: &Theme) {
    let rows: Vec<(Color32, String)> = match d.color_by {
        ColorBy::Type => {
            let total: u64 = d.legend.bytes.iter().sum::<u64>().max(1);
            let mut v: Vec<(u64, Cat)> = CATS
                .iter()
                .enumerate()
                .map(|(i, c)| (d.legend.bytes[i], *c))
                .filter(|(b, _)| *b > 0)
                .collect();
            v.sort_by_key(|a| std::cmp::Reverse(a.0));
            v.into_iter()
                .take(8)
                .map(|(b, c)| {
                    let pc = b as f64 * 100.0 / total as f64;
                    (
                        c.color(),
                        format!("{}  {pc:.0}%  {}", c.label(), format_size(b)),
                    )
                })
                .collect()
        }
        ColorBy::Size => [
            (0.002, "under 1% of this folder"),
            (0.02, "1–5%"),
            (0.08, "5–15%"),
            (0.25, "over 15%"),
        ]
        .into_iter()
        .map(|(s, l)| (heat(s), l.to_owned()))
        .collect(),
        ColorBy::Age => AGES
            .iter()
            .map(|(_, l, c)| (rgb(*c), (*l).to_owned()))
            .collect(),
    };
    let font = FontId::proportional(t.small());
    let line = t.small() + 6.0;
    let width = rows
        .iter()
        .map(|(_, l)| p.layout_no_wrap(l.clone(), font.clone(), t.text).size().x)
        .fold(0.0, f32::max);
    let panel = Rect::from_min_size(
        area.min + Vec2::splat(4.0),
        Vec2::new(width + 28.0, rows.len() as f32 * line + 10.0),
    );
    p.rect_filled(panel, 6.0, t.surface_bg.gamma_multiply(0.85));
    let mut y = area.top() + 10.0;
    let x = area.left() + 10.0;
    for (c, label) in rows {
        let sw = Rect::from_min_size(Pos2::new(x, y + 2.0), Vec2::splat(10.0));
        p.rect_filled(sw, 2.0, c);
        p.text(
            Pos2::new(x + 16.0, y),
            Align2::LEFT_TOP,
            label,
            font.clone(),
            t.text,
        );
        y += line;
    }
}

/// Point at `radius` and `angle` (clockwise from 12 o'clock) around `c`.
fn polar(c: Pos2, radius: f32, angle: f32) -> Pos2 {
    let a = angle - std::f32::consts::FRAC_PI_2;
    c + Vec2::new(a.cos(), a.sin()) * radius
}

/// The outline of a ring slice, for filling and for outlines.
fn sector(c: Pos2, ri: f32, ro: f32, a0: f32, a1: f32) -> (Vec<Pos2>, Vec<Pos2>) {
    let n = ((a1 - a0) * ro / 4.0).ceil().clamp(1.0, 256.0) as usize;
    let at = |k: usize| a0 + (a1 - a0) * k as f32 / n as f32;
    let outer = (0..=n).map(|k| polar(c, ro, at(k))).collect();
    let inner = (0..=n).map(|k| polar(c, ri, at(k))).collect();
    (inner, outer)
}

fn fill_sector(mesh: &mut egui::Mesh, inner: &[Pos2], outer: &[Pos2], color: Color32) {
    let base = mesh.vertices.len() as u32;
    for (i, o) in inner.iter().zip(outer) {
        mesh.colored_vertex(*i, color);
        mesh.colored_vertex(*o, color);
    }
    for k in 0..inner.len().saturating_sub(1) as u32 {
        let i = base + 2 * k;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
}

fn outline(inner: &[Pos2], outer: &[Pos2]) -> Vec<Pos2> {
    outer
        .iter()
        .copied()
        .chain(inner.iter().rev().copied())
        .collect()
}

/// What the pointer is over: `None` outside, `Some(None)` the centre, `Some(Some(i))` a slice.
fn sun_hit(segs: &[Seg], c: Pos2, r0: f32, ring: f32, pos: Pos2) -> Option<Option<usize>> {
    let v = pos - c;
    let d = v.length();
    if d < r0 {
        return Some(None);
    }
    let depth = ((d - r0) / ring) as usize + 1;
    let angle = (v.y.atan2(v.x) + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
    segs.iter()
        .position(|s| s.depth == depth && angle >= s.a0 && angle < s.a1)
        .map(Some)
}

fn sunburst(ui: &mut Ui, d: &mut DiskUsage, t: &Theme, act: &mut Option<Act>, height: f32) {
    let (area, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let key = (d.focus.clone(), d.version);
    if d.segs_for.as_ref() != Some(&key) {
        d.segs.clear();
        if let Some(node) = d.focus_node() {
            let mut out = Vec::new();
            segs(
                node,
                &d.focus,
                0.0,
                std::f32::consts::TAU,
                1,
                node.size,
                &mut out,
            );
            let mut legend = Summary::default();
            legend.add(node);
            d.segs = out;
            d.legend = legend;
        }
        d.segs_for = Some(key);
    }
    let Some(tree) = &d.tree else { return };
    let p = ui.painter_at(area);
    p.rect_filled(area, 4.0, t.surface_bg);
    let c = area.center();
    let radius = (area.width().min(area.height()) / 2.0 - 10.0).max(40.0);
    let rings = d.segs.iter().map(|s| s.depth).max().unwrap_or(1);
    let r0 = radius * 0.2;
    let ring = (radius - r0) / rings as f32;
    let hover = r
        .hover_pos()
        .and_then(|pos| sun_hit(&d.segs, c, r0, ring, pos));
    let name_of = |path: &[usize]| tree.at(path).map(|n| n.name.as_str()).unwrap_or("");

    let mut mesh = egui::Mesh::default();
    let mut marks = Vec::new();
    for (i, s) in d.segs.iter().enumerate() {
        let ri = r0 + ring * (s.depth - 1) as f32 + 0.5;
        let ro = r0 + ring * s.depth as f32 - 0.5;
        // A hairline gap between neighbours.
        let gap = (0.6 / ro).min((s.a1 - s.a0) * 0.2);
        let (inner, outer) = sector(c, ri, ro, s.a0 + gap / 2.0, s.a1 - gap / 2.0);
        let mut color = seg_color(s, d.color_by, t);
        let hovered = hover == Some(Some(i));
        if hovered {
            color = color.gamma_multiply(1.25);
        }
        fill_sector(&mut mesh, &inner, &outer, color);
        if hovered || d.selected.as_deref() == Some(&s.path) {
            let stroke = if hovered {
                Stroke::new(1.5, Color32::WHITE)
            } else {
                Stroke::new(2.0, t.accent)
            };
            marks.push(egui::Shape::closed_line(outline(&inner, &outer), stroke));
        }
    }
    p.add(egui::Shape::mesh(mesh));
    p.extend(marks);
    legend(&p, area, d, t);

    // Names on slices with room for them.
    let font = FontId::proportional(t.small());
    for s in &d.segs {
        let mid_r = r0 + ring * (s.depth as f32 - 0.5);
        let arc = mid_r * (s.a1 - s.a0);
        if ring < t.small() + 4.0 || arc < 40.0 {
            continue;
        }
        let bg = seg_color(s, d.color_by, t);
        let ink = if 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32 > 150.0 {
            Color32::from_gray(20)
        } else {
            Color32::WHITE
        };
        let galley = p.layout_no_wrap(name_of(&s.path).to_owned(), font.clone(), ink);
        if galley.size().x + 8.0 > arc.min(ring * 2.5) {
            continue;
        }
        let at = polar(c, mid_r, (s.a0 + s.a1) / 2.0) - galley.size() / 2.0;
        p.galley(at, galley, ink);
    }

    // The zoomed-in folder in the middle; clicking it goes up.
    let center_hover = hover == Some(None);
    let fill = if center_hover && !d.focus.is_empty() {
        t.hover
    } else {
        t.surface
    };
    p.circle(c, r0 - 1.0, fill, Stroke::new(1.0, t.line));
    if let Some(node) = d.focus_node() {
        let title = if d.focus.is_empty() {
            d.root.display().to_string()
        } else {
            node.name.clone()
        };
        let w = r0 * 1.8;
        let g1 = p.layout(
            title,
            FontId::new(t.small(), crate::fonts::semibold()),
            t.text,
            w,
        );
        let g2 = p.layout_no_wrap(
            format_size(node.size),
            FontId::proportional(t.small()),
            t.muted,
        );
        let h = g1.size().y + g2.size().y;
        let top = c.y - h / 2.0;
        let x1 = c.x - g1.size().x / 2.0;
        let x2 = c.x - g2.size().x / 2.0;
        let y2 = top + g1.size().y;
        p.galley(Pos2::new(x1, top), g1, t.text);
        p.galley(Pos2::new(x2, y2), g2, t.muted);
    }

    match hover {
        Some(None) => {
            if !d.focus.is_empty() {
                r.clone().on_hover_text_at_pointer("Up one folder");
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if r.clicked() {
                    *act = Some(Act::Up);
                }
            }
        }
        Some(Some(i)) => {
            let path = d.segs[i].path.clone();
            let (cat, cat_share, newest) = (d.segs[i].cat, d.segs[i].cat_share, d.segs[i].newest);
            if let Some(n) = tree.at(&path) {
                let (name, size, files, is_dir) = (n.name.clone(), n.size, n.files, n.is_dir());
                let full = d.path_of(&path);
                let share = d
                    .focus_node()
                    .filter(|f| f.size > 0)
                    .map(|f| size as f64 * 100.0 / f.size as f64);
                r.clone().on_hover_ui_at_pointer(|ui| {
                    ui.label(RichText::new(name).strong());
                    if let Some(full) = &full {
                        ui.label(RichText::new(full.display().to_string()).small());
                    }
                    let mut line = format!(
                        "{} · {files} file{}",
                        format_size(size),
                        if files == 1 { "" } else { "s" }
                    );
                    if let Some(pc) = share {
                        line.push_str(&format!(" · {pc:.1}%"));
                    }
                    ui.label(line);
                    let kind = if is_dir {
                        format!(
                            "Mostly {} ({:.0}%)",
                            cat.label().to_lowercase(),
                            cat_share * 100.0
                        )
                    } else {
                        cat.label().to_owned()
                    };
                    ui.label(format!("{kind} · newest change {}", age_text(newest)));
                });
                if r.double_clicked() && is_dir {
                    *act = Some(Act::Zoom(path));
                } else if r.clicked() {
                    *act = Some(Act::Select(path));
                } else if r.secondary_clicked() {
                    d.menu = Some(path.clone());
                    *act = Some(Act::Select(path));
                }
            }
        }
        None => {}
    }
    if let Some(path) = d.menu.clone()
        && let Some(n) = d.tree.as_ref().and_then(|tr| tr.at(&path))
    {
        context_menu(&r, d, &path, n, act);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn node(name: &str, kind: Kind, size: u64, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            kind,
            size,
            files: 1,
            modified: None,
            children,
        }
    }

    #[test]
    fn sunburst_slices_share_the_circle_by_size() {
        let root = node(
            "root",
            Kind::Dir,
            100,
            vec![
                node(
                    "a",
                    Kind::Dir,
                    75,
                    vec![node("x.mp4", Kind::File, 75, vec![])],
                ),
                node("b.zip", Kind::File, 25, vec![]),
                node("tiny", Kind::File, 0, vec![]),
            ],
        );
        let mut out = Vec::new();
        segs(&root, &[], 0.0, TAU, 1, 100, &mut out);
        let find = |p: &[usize]| out.iter().find(|s| s.path == p).unwrap();
        let (a, b, x) = (find(&[0]), find(&[1]), find(&[0, 0]));
        assert!((a.a1 - a.a0 - TAU * 0.75).abs() < 1e-4);
        assert!((b.a0 - a.a1).abs() < 1e-4 && (b.a1 - TAU).abs() < 1e-4);
        assert_eq!((x.depth, x.a0, x.a1), (2, a.a0, a.a1));
        // Colours come from what's inside: the folder is all video, the file an archive.
        assert_eq!((a.cat, a.cat_share, a.share), (Cat::Video, 1.0, 0.75));
        assert_eq!(b.cat, Cat::Archives);
        assert!(heat(0.001) != heat(0.5));
        let mut mixed = Summary::default();
        mixed.add(&node(
            "m",
            Kind::Dir,
            10,
            vec![
                node("p.jpg", Kind::File, 6, vec![]),
                node("q.pdf", Kind::File, 4, vec![]),
            ],
        ));
        assert_eq!(mixed.main(), (Cat::Images, 0.6));
        assert!(!out.iter().any(|s| s.path == [2]));

        let c = Pos2::new(100.0, 100.0);
        // Straight down (6 o'clock) is half way round: inside "a", first ring.
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(100.0, 125.0)),
            Some(Some(out.iter().position(|s| s.path == [0]).unwrap()))
        );
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(101.0, 101.0)),
            Some(None)
        );
        // 10 o'clock is in "b" (the last quarter).
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(85.0, 92.0)),
            Some(Some(out.iter().position(|s| s.path == [1]).unwrap()))
        );
    }
}
