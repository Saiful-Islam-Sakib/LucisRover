//! "Find duplicate files": scans the current folder (or the selected folders) in the
//! background, lists groups of identical files and sends the ticked copies to the Recycle Bin.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Id, Modal, RichText, Sense, Ui};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::dups::{self, Group, Options, Progress};
use lucis_rover_ops::exec::Policy;
use lucis_rover_ops::step::Step;

use crate::app::App;
use crate::jobs::What;
use crate::search_ui::{ghost_button, primary_button};
use crate::theme::{Theme, glyph};

const MIN_SIZES: [(&str, u64); 6] = [
    ("Any size", 1),
    ("1 KB or larger", 1 << 10),
    ("100 KB or larger", 100 << 10),
    ("1 MB or larger", 1 << 20),
    ("10 MB or larger", 10 << 20),
    ("100 MB or larger", 100 << 20),
];

struct Scan {
    progress: Arc<Progress>,
    result: Arc<Mutex<Option<Vec<Group>>>>,
    started: Instant,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct DupFinder {
    roots: Vec<PathBuf>,
    min_size: usize,
    include_hidden: bool,
    scan: Option<Scan>,
    /// Set once a scan has finished: (files looked at, time taken).
    done: Option<(u64, Duration)>,
    groups: Vec<Group>,
    marked: Vec<Vec<bool>>,
    /// Bytes sent to the Recycle Bin from this dialog.
    freed: u64,
}

impl DupFinder {
    fn start(&mut self, ctx: &egui::Context) {
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let opts = Options {
            min_size: MIN_SIZES[self.min_size].1,
            include_hidden: self.include_hidden,
        };
        let (p, r, roots, ctx) = (
            progress.clone(),
            result.clone(),
            self.roots.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let groups = dups::find(&roots, &opts, &p);
            if !p.cancel.load(Ordering::Relaxed) {
                *r.lock().expect("not poisoned") = Some(groups);
                ctx.request_repaint();
            }
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
        });
        self.done = None;
        self.freed = 0;
        self.groups.clear();
        self.marked.clear();
    }

    fn poll(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        let Some(groups) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
        let files = scan.progress.files_seen.load(Ordering::Relaxed);
        self.done = Some((files, scan.started.elapsed()));
        self.marked = groups.iter().map(|g| vec![false; g.files.len()]).collect();
        self.groups = groups;
        self.scan = None;
        self.keep(Keep::Newest);
    }

    /// Ticks every file except the one `rule` keeps in each group.
    fn keep(&mut self, rule: Keep) {
        for (g, marks) in self.groups.iter().zip(&mut self.marked) {
            let keep = match rule {
                Keep::None => {
                    marks.iter_mut().for_each(|m| *m = false);
                    continue;
                }
                Keep::Newest => (0..g.files.len()).max_by_key(|&i| g.files[i].modified),
                Keep::Oldest => (0..g.files.len()).min_by_key(|&i| g.files[i].modified),
                Keep::ShortestPath => {
                    (0..g.files.len()).min_by_key(|&i| (g.files[i].path.as_os_str().len(), i))
                }
            };
            for (i, m) in marks.iter_mut().enumerate() {
                *m = Some(i) != keep;
            }
        }
    }

    fn marked_paths(&self) -> Vec<PathBuf> {
        self.groups
            .iter()
            .zip(&self.marked)
            .flat_map(|(g, m)| {
                g.files
                    .iter()
                    .zip(m)
                    .filter(|(_, m)| **m)
                    .map(|(f, _)| f.path.clone())
            })
            .collect()
    }

    /// Groups where every copy is ticked: deleting would lose the file entirely.
    fn all_marked_groups(&self) -> usize {
        self.marked.iter().filter(|m| m.iter().all(|&x| x)).count()
    }

    fn remove(&mut self, gone: &[PathBuf]) {
        for (g, m) in self.groups.iter_mut().zip(&mut self.marked) {
            let mut i = 0;
            while i < g.files.len() {
                if gone.contains(&g.files[i].path) {
                    self.freed += g.size;
                    g.files.remove(i);
                    m.remove(i);
                } else {
                    i += 1;
                }
            }
        }
        let keep: Vec<bool> = self.groups.iter().map(|g| g.files.len() > 1).collect();
        let mut it = keep.iter();
        self.groups.retain(|_| *it.next().expect("same length"));
        let mut it = keep.iter();
        self.marked.retain(|_| *it.next().expect("same length"));
    }

    fn display(&self, p: &Path) -> String {
        self.roots
            .iter()
            .find_map(|r| p.strip_prefix(r).ok())
            .map(|rel| rel.display().to_string())
            .unwrap_or_else(|| p.display().to_string())
    }
}

#[derive(Clone, Copy)]
enum Keep {
    Newest,
    Oldest,
    ShortestPath,
    None,
}

enum Row {
    Header(usize),
    File(usize, usize),
}

impl App {
    /// Scans the selected folders on side `s`, or the folder it shows when none are selected.
    pub(crate) fn open_find_duplicates(&mut self, s: usize) {
        let mut roots: Vec<PathBuf> = self
            .pane(s)
            .selected_entries()
            .filter(|e| e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if roots.is_empty() {
            match self.pane(s).current() {
                Some(p) if p.is_dir() => roots.push(p.to_path_buf()),
                _ => {
                    self.notify("Open a folder to look for duplicates in.");
                    return;
                }
            }
        }
        let mut d = DupFinder {
            roots,
            min_size: 1,
            include_hidden: false,
            scan: None,
            done: None,
            groups: Vec::new(),
            marked: Vec::new(),
            freed: 0,
        };
        d.start(&self.ctx);
        self.dups = Some(d);
    }

    pub(crate) fn dups_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.dups else {
            return;
        };
        d.poll();
        if d.scan.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        let mut close = false;
        let mut trash: Option<Vec<PathBuf>> = None;
        let mut reveal: Option<PathBuf> = None;
        let r = Modal::new(Id::unique("find-duplicates")).show(ctx, |ui| {
            ui.set_width(820.0);
            ui.heading("Find duplicate files");
            let roots = d
                .roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            ui.label(RichText::new(format!("In {roots} and its subfolders")).color(t.muted));
            ui.add_space(10.0);
            options_row(ui, d, &t);
            ui.add_space(10.0);
            if let Some(scan) = &d.scan {
                scanning(ui, scan, &t);
            } else if d.groups.is_empty() {
                let (files, took) = d.done.unwrap_or_default();
                empty(ui, &t, files, took, d.freed);
            } else {
                results(ui, d, &t, &mut reveal);
            }
            ui.add_space(10.0);
            footer(ui, d, &t, &mut close, &mut trash);
        });
        if close || r.should_close() {
            self.dups = None;
            return;
        }
        if let Some(paths) = trash
            && !paths.is_empty()
        {
            if let Some(d) = &mut self.dups {
                d.remove(&paths);
            }
            self.start_steps(
                What::Trash(paths.clone()),
                vec![Step::Trash(paths)],
                Policy::Skip,
            );
        }
        if let Some(path) = reveal
            && let Some(dir) = path.parent()
        {
            let s = self.active;
            self.sides[s].address = None;
            self.pane_mut(s)
                .navigate_selecting(dir.to_path_buf(), path.clone());
            self.dups = None;
        }
    }
}

fn options_row(ui: &mut Ui, d: &mut DupFinder, t: &Theme) {
    ui.horizontal(|ui| {
        let before = (d.min_size, d.include_hidden);
        egui::ComboBox::from_id_salt("dups-min")
            .selected_text(MIN_SIZES[d.min_size].0)
            .width(170.0)
            .show_ui(ui, |ui| {
                for (i, (label, _)) in MIN_SIZES.iter().enumerate() {
                    ui.selectable_value(&mut d.min_size, i, *label);
                }
            });
        ui.add_space(8.0);
        ui.checkbox(&mut d.include_hidden, "Include hidden and system files");
        if before != (d.min_size, d.include_hidden) {
            d.start(ui.ctx());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if d.scan.is_some() {
                if ghost_button(ui, t, None, "Stop", false).clicked() {
                    d.scan = None;
                    d.done = Some((0, Duration::ZERO));
                }
            } else if ghost_button(ui, t, Some(glyph::REFRESH), "Scan again", false).clicked() {
                d.start(ui.ctx());
            }
        });
    });
}

fn scanning(ui: &mut Ui, scan: &Scan, t: &Theme) {
    let p = &scan.progress;
    let files = p.files_seen.load(Ordering::Relaxed);
    let (label, frac) = match p.stage.load(Ordering::Relaxed) {
        0 => (format!("Listing files… {files} found"), None),
        stage => {
            let (done, total) = (
                p.bytes_done.load(Ordering::Relaxed),
                p.bytes_total.load(Ordering::Relaxed).max(1),
            );
            let what = if stage == 1 {
                "Comparing files with the same size"
            } else {
                "Checking full contents"
            };
            (
                format!("{what}… {} of {}", format_size(done), format_size(total)),
                Some(done as f32 / total as f32),
            )
        }
    };
    card(ui, t, 140.0, |ui| {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new(label).color(t.text));
            });
            ui.add_space(10.0);
            let bar = egui::ProgressBar::new(frac.unwrap_or(0.0))
                .desired_width(420.0)
                .fill(t.accent);
            ui.add(if frac.is_none() {
                bar.animate(true)
            } else {
                bar
            });
        });
    });
}

fn empty(ui: &mut Ui, t: &Theme, files: u64, took: Duration, freed: u64) {
    card(ui, t, 140.0, |ui| {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            let (title, sub) = if freed > 0 {
                (
                    "All duplicates cleaned up".to_owned(),
                    format!("{} moved to the Recycle Bin", format_size(freed)),
                )
            } else {
                (
                    "No duplicates found".to_owned(),
                    format!("Compared {files} files in {:.1} s", took.as_secs_f32()),
                )
            };
            ui.label(RichText::new(title).size(t.label() + 3.0));
            ui.label(RichText::new(sub).color(t.muted));
        });
    });
}

fn results(ui: &mut Ui, d: &mut DupFinder, t: &Theme, reveal: &mut Option<PathBuf>) {
    let wasted: u64 = d.groups.iter().map(Group::wasted).sum();
    let copies: usize = d.groups.iter().map(|g| g.files.len() - 1).sum();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} group{} · {copies} extra cop{} · {} can be freed",
                d.groups.len(),
                if d.groups.len() == 1 { "" } else { "s" },
                if copies == 1 { "y" } else { "ies" },
                format_size(wasted)
            ))
            .color(t.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("Auto-select ⏷", |ui| {
                for (label, rule) in [
                    ("Keep the newest copy", Keep::Newest),
                    ("Keep the oldest copy", Keep::Oldest),
                    ("Keep the shortest path", Keep::ShortestPath),
                    ("Clear selection", Keep::None),
                ] {
                    if ui.button(label).clicked() {
                        d.keep(rule);
                    }
                }
            });
        });
    });
    ui.add_space(6.0);

    let rows: Vec<Row> = d
        .groups
        .iter()
        .enumerate()
        .flat_map(|(g, grp)| {
            std::iter::once(Row::Header(g))
                .chain((0..grp.files.len()).map(move |f| Row::File(g, f)))
        })
        .collect();
    const ROW: f32 = 26.0;
    card(ui, t, 0.0, |ui| {
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .auto_shrink([false, true])
            .show_rows(ui, ROW, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for row in &rows[range] {
                    match *row {
                        Row::Header(g) => group_header(ui, t, &d.groups[g], ROW),
                        Row::File(g, f) => {
                            let file = &d.groups[g].files[f];
                            let name = d.display(&file.path);
                            let r = file_row(ui, t, &name, file.modified, &mut d.marked[g][f], ROW);
                            if r.double_clicked() {
                                *reveal = Some(file.path.clone());
                            }
                            r.on_hover_text(format!(
                                "{}\nDouble-click to show it in the folder",
                                file.path.display()
                            ));
                        }
                    }
                }
            });
    });
}

fn group_header(ui: &mut Ui, t: &Theme, g: &Group, h: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
    let text = format!(
        "{} copies of {} each  ·  {} extra",
        g.files.len(),
        format_size(g.size),
        format_size(g.wasted())
    );
    ui.painter().text(
        rect.left_bottom() + egui::vec2(2.0, -5.0),
        egui::Align2::LEFT_BOTTOM,
        text,
        egui::TextStyle::Small.resolve(ui.style()),
        t.muted,
    );
}

fn file_row(
    ui: &mut Ui,
    t: &Theme,
    name: &str,
    modified: Option<std::time::SystemTime>,
    marked: &mut bool,
    h: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, t.round(4.0, h), t.hover);
    }
    let check = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 0.0), egui::vec2(24.0, h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(check));
    child.checkbox(marked, "");
    if resp.clicked() {
        *marked = !*marked;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let date = modified
        .map(|m| {
            chrono::DateTime::<chrono::Local>::from(m)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let date_w = 130.0;
    let name_rect = egui::Rect::from_min_max(
        rect.min + egui::vec2(36.0, 0.0),
        egui::pos2(rect.right() - date_w - 8.0, rect.bottom()),
    );
    let color = if *marked { t.danger } else { t.text };
    ui.painter()
        .with_clip_rect(name_rect.intersect(ui.clip_rect()))
        .text(
            name_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            name,
            font,
            color,
        );
    ui.painter().text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        date,
        egui::TextStyle::Small.resolve(ui.style()),
        t.muted,
    );
    resp
}

fn footer(
    ui: &mut Ui,
    d: &DupFinder,
    t: &Theme,
    close: &mut bool,
    trash: &mut Option<Vec<PathBuf>>,
) {
    let marked = d.marked_paths();
    let all = d.all_marked_groups();
    let bytes: u64 = d
        .groups
        .iter()
        .zip(&d.marked)
        .map(|(g, m)| g.size * m.iter().filter(|&&x| x).count() as u64)
        .sum();
    ui.horizontal(|ui| {
        if all > 0 {
            ui.label(
                RichText::new(format!(
                    "Every copy is ticked in {all} group{} — leave at least one",
                    if all == 1 { "" } else { "s" }
                ))
                .color(t.warn),
            );
        } else if !marked.is_empty() {
            ui.label(
                RichText::new(format!(
                    "{} selected · {}",
                    marked.len(),
                    format_size(bytes)
                ))
                .color(t.muted),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ghost_button(ui, t, None, "Close", false).clicked() {
                *close = true;
            }
            ui.add_space(6.0);
            let ok = !marked.is_empty() && all == 0;
            let r = ui.add_enabled_ui(ok, |ui| {
                primary_button(ui, t, glyph::DELETE, "Move to Recycle Bin")
            });
            if ok && r.inner.clicked() {
                *trash = Some(marked);
            }
        });
    });
}

fn card(ui: &mut Ui, t: &Theme, min_h: f32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius())
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(min_h);
            add(ui);
        });
}
