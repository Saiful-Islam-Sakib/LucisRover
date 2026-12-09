//! "Disk usage": scans a folder or drive in the background and shows where the space went, as a
//! sorted list next to a squarified treemap. Click to select, double-click a folder to zoom in,
//! right-click to open, show in the file list or recycle.

pub(crate) use super::state::ColorBy;
use super::state::{DiskUsageModel, Scan, Summary, ext_of};
use super::treemap::{Cell, treemap};
use crate::app::App;
use crate::jobs::What;
use crate::services::{
    scan_receipts::{Recycled, ScanUpdate},
    wake::Wake,
};
use crate::theme::{Theme, file_type_color, glyph};
use crate::ui::widgets::ghost_button;
use egui::{Align, Align2, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Ui, Vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::du::{Kind, Node};
use lucis_rover_ops::exec::Policy;
use lucis_rover_ops::step::Step;
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::Duration,
};

use super::sunburst::{Seg, sunburst};

pub(crate) struct DiskUsage {
    pub(super) state: DiskUsageModel,
    pub(super) cells: Vec<Cell>,
    /// What `cells` was laid out for: (focus, size of the area, tree version).
    pub(super) laid_out: Option<(Vec<usize>, Vec2, u64)>,
    /// Rings instead of rectangles.
    pub(super) sunburst: bool,
    pub(super) segs: Vec<Seg>,
    /// What `segs` was built for: (focus, tree version).
    pub(super) segs_for: Option<(Vec<usize>, u64)>,
    /// What the sunburst's colours mean.
    pub(super) color_by: ColorBy,
    /// Bytes per file category in the zoomed-in folder, for the legend.
    pub(super) legend: Summary,
}

impl DiskUsage {
    pub(crate) fn snapshot(&self) -> Option<u64> {
        self.state.snapshot()
    }

    pub(crate) fn confirm_recycled(
        &mut self,
        recycled: &Recycled,
        origin: Option<u64>,
        wake: &Wake,
    ) -> bool {
        match self.state.recycled(recycled, origin) {
            ScanUpdate::Rescan => self.state.start(wake),
            ScanUpdate::RootRecycled => return true,
            ScanUpdate::Unchanged | ScanUpdate::Apply => {}
        }
        false
    }

    fn new(root: PathBuf, sunburst: bool, color_by: ColorBy, ctx: &egui::Context) -> Self {
        Self {
            state: DiskUsageModel::new(root, &crate::ui::repaint::wake(ctx)),
            cells: Vec::new(),
            laid_out: None,
            sunburst,
            segs: Vec::new(),
            segs_for: None,
            color_by,
            legend: Summary::default(),
        }
    }
}

pub(super) enum Act {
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
        self.features.disk_usage = Some(DiskUsage::new(
            root,
            self.preferences.settings.disk_usage_sunburst,
            self.preferences.settings.disk_usage_color,
            &self.ctx,
        ));
    }

    pub(crate) fn disk_usage_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.features.disk_usage else {
            return;
        };
        d.state.poll();
        if d.state.scan.is_some() {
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
            self.features.disk_usage = None;
            return;
        }
        let Some(act) = act else {
            return;
        };
        let Some(d) = &mut self.features.disk_usage else {
            return;
        };
        match act {
            Act::Zoom(p) => d.state.zoom(p),
            Act::Up => d.state.up(),
            Act::Select(p) => d.state.selected = Some(p),
            Act::Rescan => d.state.start(&crate::ui::repaint::wake(ctx)),
            Act::Stop => d.state.stop(),
            Act::Chart(sunburst) => {
                d.sunburst = sunburst;
                d.state.menu = None;
                self.preferences.settings.disk_usage_sunburst = sunburst;
            }
            Act::ColorBy(c) => {
                d.color_by = c;
                self.preferences.settings.disk_usage_color = c;
            }
            Act::Open(path) => self.open_files(vec![path]),
            Act::Reveal(path) => {
                let s = self.navigation.active;
                self.navigation.sides[s].address = None;
                if path.is_dir() {
                    self.open_folder(s, path);
                } else if let Some(dir) = path.parent() {
                    self.pane_mut(s)
                        .navigate_selecting(dir.to_path_buf(), path.clone());
                }
            }
            Act::Trash(p) => {
                if let Some(path) = d.state.path_of(&p) {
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
    if let Some(error) = &d.state.error {
        ui.label(RichText::new(error).color(t.warn));
        return;
    }
    if let Some(scan) = &d.state.scan {
        scanning(ui, scan, t);
        return;
    }
    let Some(focus) = d.state.focus_node() else {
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
        let up = ui.add_enabled_ui(!d.state.focus.is_empty(), |ui| {
            ghost_button(ui, t, Some(glyph::UP), "Up", false)
        });
        if up.inner.on_hover_text("Up one folder").clicked() {
            *act = Some(Act::Up);
        }
        // Breadcrumb: root › a › b
        let root_name = d.state.root.display().to_string();
        if ui.link(RichText::new(root_name).strong()).clicked() {
            *act = Some(Act::Zoom(Vec::new()));
        }
        if let Some(tree) = &d.state.tree {
            let mut n = tree;
            for (k, &i) in d.state.focus.iter().enumerate() {
                let Some(c) = n.children.get(i) else { break };
                n = c;
                ui.label(RichText::new("›").color(t.muted));
                if ui.link(&n.name).clicked() {
                    *act = Some(Act::Zoom(d.state.focus[..=k].to_vec()));
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if d.state.tree.is_some() && d.state.scan.is_none() {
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
            if d.state.scan.is_some() {
                if ghost_button(ui, t, None, "Stop", false).clicked() {
                    *act = Some(Act::Stop);
                }
            } else if ghost_button(ui, t, Some(glyph::REFRESH), "Scan again", false).clicked() {
                *act = Some(Act::Rescan);
            }
            if let (Some(node), Some((took, stopped, errors, _))) =
                (d.state.focus_node(), d.state.done)
            {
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
    let current = p.current_path();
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
        match current {
            Ok(path) => {
                ui.label(
                    RichText::new(path.display().to_string())
                        .small()
                        .color(t.muted),
                );
            }
            Err(error) => {
                ui.label(RichText::new(error).small().color(t.warn));
            }
        }
    });
}

fn list(ui: &mut Ui, d: &DiskUsage, total: u64, t: &Theme, act: &mut Option<Act>) {
    let Some(focus) = d.state.focus_node() else {
        return;
    };
    let row_h = 34.0;
    egui::ScrollArea::vertical()
        .id_salt("du-list")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, focus.children.len(), |ui, range| {
            for i in range {
                let c = &focus.children[i];
                let path = [d.state.focus.as_slice(), &[i]].concat();
                let selected = d.state.selected.as_ref() == Some(&path);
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

pub(super) fn context_menu(
    r: &egui::Response,
    d: &DiskUsage,
    path: &[usize],
    node: &Node,
    act: &mut Option<Act>,
) {
    let Some(full) = d.state.path_of(path) else {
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
