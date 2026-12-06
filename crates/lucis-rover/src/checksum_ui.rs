//! "Checksums" window: digests of the selected files computed in the background, copied,
//! compared with a pasted digest or with each other, saved as a checksum list, or checked
//! against a list (`*.sha256`, `SHA256SUMS`, `*.md5`, `*.b3`, `*.sfv`, …).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use egui::{Align, FontId, Id, Key, Layout, Modifiers, RichText, Ui};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::{names, osfs};

use crate::app::App;
use crate::checksum::{self, Algo};
use crate::compare_ui::{green, red};
use crate::search_ui::{ghost_button, primary_button};
use crate::theme::{self, Theme, glyph};

type Done = (usize, Vec<Algo>, Result<Vec<String>, String>);

struct Shared {
    done: AtomicU64,
    cancel: AtomicBool,
    finished: AtomicBool,
    current: Mutex<Option<usize>>,
    results: Mutex<Vec<Done>>,
}

struct Job {
    shared: Arc<Shared>,
    total: u64,
}

struct Row {
    path: PathBuf,
    size: Option<u64>,
    hex: [Option<String>; 6],
    /// Digest the row is checked against (from a checksum list).
    expected: Option<(Algo, String)>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Ok,
    Failed,
    Missing,
    Pending,
}

impl Row {
    fn new(path: PathBuf, expected: Option<(Algo, String)>) -> Row {
        let meta = osfs::metadata(&path);
        let error = match &meta {
            Ok(m) if m.is_file() => None,
            Ok(_) => Some("Not a file".to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("Missing".to_owned()),
            Err(e) => Some(e.to_string()),
        };
        Row {
            size: meta.ok().map(|m| m.len()),
            path,
            hex: Default::default(),
            expected,
            error,
        }
    }

    fn verdict(&self) -> Option<Verdict> {
        let (algo, want) = self.expected.as_ref()?;
        Some(if self.error.is_some() {
            Verdict::Missing
        } else {
            match &self.hex[algo.index()] {
                Some(h) if h == want => Verdict::Ok,
                Some(_) => Verdict::Failed,
                None => Verdict::Pending,
            }
        })
    }
}

pub(crate) struct Checksums {
    rows: Vec<Row>,
    on: [bool; 6],
    /// The checksum list being verified.
    list: Option<PathBuf>,
    pasted: String,
    job: Option<Job>,
    status: Option<String>,
}

enum Act {
    Toggle(Algo),
    Cancel,
    Save(Algo),
    CopyAll,
    Close,
}

impl Checksums {
    fn new(rows: Vec<Row>, on: [bool; 6], list: Option<PathBuf>, ctx: &egui::Context) -> Self {
        let mut c = Checksums {
            rows,
            on,
            list,
            pasted: String::new(),
            job: None,
            status: None,
        };
        c.start(ctx);
        c
    }

    fn algos(&self) -> Vec<Algo> {
        Algo::ALL
            .into_iter()
            .filter(|a| self.on[a.index()])
            .collect()
    }

    /// Hashes whatever is still missing for the ticked algorithms (and listed digests).
    fn start(&mut self, ctx: &egui::Context) {
        self.cancel();
        let on = self.on;
        let work: Vec<(usize, PathBuf, Vec<Algo>)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.error.is_none())
            .filter_map(|(i, r)| {
                let want: Vec<Algo> = Algo::ALL
                    .into_iter()
                    .filter(|a| on[a.index()] || r.expected.as_ref().is_some_and(|e| e.0 == *a))
                    .filter(|a| r.hex[a.index()].is_none())
                    .collect();
                (!want.is_empty()).then(|| (i, r.path.clone(), want))
            })
            .collect();
        if work.is_empty() {
            return;
        }
        let total = work
            .iter()
            .map(|(i, ..)| self.rows[*i].size.unwrap_or(0))
            .sum();
        let shared = Arc::new(Shared {
            done: AtomicU64::new(0),
            cancel: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            current: Mutex::new(None),
            results: Mutex::new(Vec::new()),
        });
        let sh = shared.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (i, path, algos) in work {
                if sh.cancel.load(Ordering::Relaxed) {
                    break;
                }
                *sh.current.lock().unwrap() = Some(i);
                let r = checksum::hash_file(&path, &algos, &sh.done, &sh.cancel);
                if r.as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted)
                {
                    break;
                }
                let r = r.map_err(|e| e.to_string());
                sh.results.lock().unwrap().push((i, algos, r));
                ctx.request_repaint();
            }
            sh.finished.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
        self.job = Some(Job { shared, total });
    }

    fn cancel(&mut self) {
        if let Some(j) = self.job.take() {
            j.shared.cancel.store(true, Ordering::Relaxed);
            self.drain(&j);
        }
    }

    fn drain(&mut self, j: &Job) {
        for (i, algos, r) in j.shared.results.lock().unwrap().drain(..) {
            let row = &mut self.rows[i];
            match r {
                Ok(hex) => {
                    for (a, h) in algos.into_iter().zip(hex) {
                        row.hex[a.index()] = Some(h);
                    }
                }
                Err(e) => row.error = Some(e),
            }
        }
    }

    fn poll(&mut self) {
        if let Some(j) = self.job.take() {
            self.drain(&j);
            if !j.shared.finished.load(Ordering::Relaxed) {
                self.job = Some(j);
            }
        }
    }

    /// The row and algorithm whose digest equals the pasted one.
    fn pasted_match(&self) -> Option<Result<(usize, Algo), ()>> {
        let want = checksum::normalize(&self.pasted)?;
        Some(
            self.rows
                .iter()
                .enumerate()
                .find_map(|(i, r)| {
                    Algo::ALL
                        .into_iter()
                        .find(|a| r.hex[a.index()].as_deref() == Some(want.as_str()))
                        .map(|a| (i, a))
                })
                .ok_or(()),
        )
    }

    /// For exactly two files: whether they match, by the first algorithm both have.
    fn pair_verdict(&self) -> Option<(bool, Algo)> {
        let [a, b] = self.rows.as_slice() else {
            return None;
        };
        if self.list.is_some() {
            return None;
        }
        Algo::ALL.into_iter().find_map(|x| {
            let i = x.index();
            Some((a.hex[i].as_ref()? == b.hex[i].as_ref()?, x))
        })
    }

    fn save(&mut self, algo: Algo) {
        let items: Vec<(&Path, &str)> = self
            .rows
            .iter()
            .filter_map(|r| Some((r.path.as_path(), r.hex[algo.index()].as_deref()?)))
            .collect();
        if items.is_empty() {
            return;
        }
        let paths: Vec<&Path> = items.iter().map(|i| i.0).collect();
        let Some(base) = checksum::common_folder(&paths) else {
            return;
        };
        let stem = match paths.as_slice() {
            [one] => one
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => "checksums".to_owned(),
        };
        let name = format!("{stem}.{}", algo.ext());
        let mut target = base.join(&name);
        if target.exists() {
            target = names::unique_path(&base, &name, false, names::UniqueStyle::Numbered);
        }
        let text = checksum::list_text(algo, &base, &items);
        self.status = Some(match osfs::write(&target, text) {
            Ok(()) => format!(
                "Saved {}",
                target.file_name().unwrap_or_default().to_string_lossy()
            ),
            Err(e) => format!("Couldn't save the list: {e}"),
        });
    }

    fn all_text(&self) -> String {
        let mut out = String::new();
        for a in self.algos() {
            let items: Vec<(&Path, &str)> = self
                .rows
                .iter()
                .filter_map(|r| Some((r.path.as_path(), r.hex[a.index()].as_deref()?)))
                .collect();
            if items.is_empty() {
                continue;
            }
            if self.algos().len() > 1 {
                out.push_str(&format!("# {}\n", a.name()));
            }
            let paths: Vec<&Path> = items.iter().map(|i| i.0).collect();
            let base = checksum::common_folder(&paths).unwrap_or_default();
            out.push_str(&checksum::list_text(a, &base, &items));
        }
        out
    }
}

impl Drop for Checksums {
    fn drop(&mut self) {
        if let Some(j) = &self.job {
            j.shared.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl App {
    /// "Checksums…": the selected files, or the files named in a selected checksum list.
    pub(crate) fn open_checksums(&mut self, s: usize) {
        let paths: Vec<PathBuf> = self
            .pane(s)
            .selected_entries()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            self.notify("Select one or more files to calculate checksums.");
            return;
        }
        let mut on = [false; 6];
        for a in Algo::ALL {
            on[a.index()] = self.settings.checksum_algos.iter().any(|n| n == a.name());
        }
        if !on.contains(&true) {
            on[Algo::Sha256.index()] = true;
        }
        if let [list] = paths.as_slice()
            && checksum::is_list(list)
        {
            match checksum::read_list(list) {
                Ok(entries) if !entries.is_empty() => {
                    let rows = entries
                        .into_iter()
                        .map(|(p, a, h)| Row::new(p, Some((a, h))))
                        .collect();
                    self.checksums = Some(Checksums::new(
                        rows,
                        [false; 6],
                        Some(list.clone()),
                        &self.ctx,
                    ));
                    return;
                }
                Ok(_) => {}
                Err(e) => {
                    self.notify(format!("Couldn't read the checksum list: {e}"));
                    return;
                }
            }
        }
        let rows = paths.into_iter().map(|p| Row::new(p, None)).collect();
        self.checksums = Some(Checksums::new(rows, on, None, &self.ctx));
    }

    pub(crate) fn checksums_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(c) = &mut self.checksums else {
            return;
        };
        c.poll();
        let mut act = None;
        if !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            act = Some(Act::Close);
        }
        let mut open = true;
        egui::Window::new("Checksums")
            .id(Id::unique("checksums"))
            .open(&mut open)
            .default_size([760.0, 460.0])
            .min_size([520.0, 300.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| body(ui, c, &t, &mut act));
        if !open {
            act = Some(Act::Close);
        }
        let Some(act) = act else { return };
        match act {
            Act::Toggle(a) => {
                c.on[a.index()] = !c.on[a.index()];
                if c.list.is_none() {
                    self.settings.checksum_algos =
                        c.algos().iter().map(|a| a.name().to_owned()).collect();
                }
                c.start(ctx);
            }
            Act::Cancel => c.cancel(),
            Act::Save(a) => c.save(a),
            Act::CopyAll => {
                ctx.copy_text(c.all_text());
                c.status = Some("Copied".to_owned());
            }
            Act::Close => self.checksums = None,
        }
    }
}

fn body(ui: &mut Ui, c: &mut Checksums, t: &Theme, act: &mut Option<Act>) {
    let mono = FontId::monospace(t.font * 0.92);
    if let Some(list) = &c.list {
        let counts = |v: Verdict| c.rows.iter().filter(|r| r.verdict() == Some(v)).count();
        let (ok, bad, missing) = (
            counts(Verdict::Ok),
            counts(Verdict::Failed),
            counts(Verdict::Missing),
        );
        ui.label(
            RichText::new(format!(
                "Checking {} · {} files",
                list.file_name().unwrap_or_default().to_string_lossy(),
                c.rows.len()
            ))
            .strong(),
        );
        ui.horizontal(|ui| {
            badge(ui, glyph::CHECK, &format!("{ok} OK"), green(t));
            if bad > 0 {
                ui.label(
                    RichText::new(format!("{bad} failed"))
                        .color(red(t))
                        .strong(),
                );
            }
            if missing > 0 {
                ui.label(RichText::new(format!("{missing} missing or unreadable")).color(red(t)));
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Algorithms").color(t.muted));
            for a in Algo::ALL {
                let mut on = c.on[a.index()];
                if ui.checkbox(&mut on, a.name()).changed() {
                    *act = Some(Act::Toggle(a));
                }
            }
        });
    }
    if let Some(j) = &c.job {
        let done = j.shared.done.load(Ordering::Relaxed);
        let frac = if j.total == 0 {
            0.0
        } else {
            done as f32 / j.total as f32
        };
        let name = j
            .shared
            .current
            .lock()
            .unwrap()
            .and_then(|i| c.rows.get(i))
            .and_then(|r| r.path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(frac.min(1.0))
                    .desired_width(ui.available_width() - 90.0)
                    .text(format!(
                        "{name} · {} of {}",
                        format_size(done),
                        format_size(j.total)
                    )),
            );
            if ui.button("Cancel").clicked() {
                *act = Some(Act::Cancel);
            }
        });
    }
    if let Some((same, a)) = c.pair_verdict() {
        let (g, text, col) = if same {
            (
                glyph::CHECK,
                format!("The files are identical ({})", a.name()),
                green(t),
            )
        } else {
            (
                glyph::WARNING,
                format!("The files are different ({})", a.name()),
                red(t),
            )
        };
        badge(ui, g, &text, col);
    }
    ui.separator();

    let matched = c.pasted_match();
    let shown: Vec<Algo> = if c.list.is_some() {
        Vec::new()
    } else {
        c.algos()
    };
    let bottom = 78.0;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - bottom).max(80.0))
        .show(ui, |ui| {
            for (i, r) in c.rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = r.path.file_name().unwrap_or_default().to_string_lossy();
                    ui.label(RichText::new(name).strong())
                        .on_hover_text(r.path.to_string_lossy());
                    if let Some(sz) = r.size {
                        ui.label(RichText::new(format_size(sz)).color(t.muted));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        match r.verdict() {
                            Some(Verdict::Ok) => {
                                ui.label(RichText::new("OK").color(green(t)).strong());
                            }
                            Some(Verdict::Failed) => {
                                ui.label(RichText::new("FAILED").color(red(t)).strong());
                            }
                            Some(Verdict::Missing) => {
                                ui.label(
                                    RichText::new(r.error.as_deref().unwrap_or("Missing"))
                                        .color(red(t)),
                                );
                            }
                            Some(Verdict::Pending) => {
                                ui.label(RichText::new("…").color(t.muted));
                            }
                            None => {
                                if let Some(e) = &r.error {
                                    ui.label(RichText::new(e).color(red(t)));
                                }
                            }
                        }
                    });
                });
                let expected = r.expected.as_ref().map(|e| e.0);
                for a in shown.iter().copied().chain(expected) {
                    if r.error.is_some() {
                        break;
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.add_sized(
                            [64.0, 18.0],
                            egui::Label::new(RichText::new(a.name()).color(t.muted)),
                        );
                        let hit = matches!(matched, Some(Ok((m, ma))) if m == i && ma == a);
                        match &r.hex[a.index()] {
                            Some(h) => {
                                let mut text = RichText::new(h).font(mono.clone());
                                if hit {
                                    text = text.color(green(t)).strong();
                                }
                                ui.add(egui::Label::new(text).selectable(true).wrap());
                                if theme::icon_button(ui, glyph::COPY, true)
                                    .on_hover_text("Copy")
                                    .clicked()
                                {
                                    ui.ctx().copy_text(h.clone());
                                }
                            }
                            None if r.error.is_none() => {
                                ui.label(RichText::new("calculating…").color(t.faint));
                            }
                            None => {}
                        }
                    });
                    if let (Some((ea, want)), Some(Verdict::Failed)) = (&r.expected, r.verdict())
                        && *ea == a
                    {
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            ui.add_sized(
                                [64.0, 18.0],
                                egui::Label::new(RichText::new("expected").color(t.muted)),
                            );
                            ui.label(RichText::new(want).font(mono.clone()).color(red(t)));
                        });
                    }
                }
                ui.add_space(6.0);
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Compare with");
        ui.add(
            egui::TextEdit::singleline(&mut c.pasted)
                .hint_text("Paste a checksum")
                .font(mono.clone())
                .desired_width(ui.available_width() * 0.6),
        );
        match matched {
            Some(Ok((i, a))) => {
                let n = c.rows[i]
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let text = if c.rows.len() > 1 {
                    format!("Matches {n} ({})", a.name())
                } else {
                    format!("Matches ({})", a.name())
                };
                badge(ui, glyph::CHECK, &text, green(t));
            }
            Some(Err(())) if c.job.is_none() => {
                badge(ui, glyph::WARNING, "No match", red(t));
            }
            _ => {}
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if c.list.is_none() {
            if ghost_button(ui, t, Some(glyph::COPY), "Copy all", false).clicked() {
                *act = Some(Act::CopyAll);
            }
            if let Some(&a) = c.algos().first()
                && c.job.is_none()
                && ghost_button(ui, t, None, &format!("Save .{} list", a.ext()), false)
                    .on_hover_text("Write a checksum list next to the files")
                    .clicked()
            {
                *act = Some(Act::Save(a));
            }
        }
        if let Some(s) = &c.status {
            ui.label(RichText::new(s).color(t.muted));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary_button(ui, t, glyph::CHECK, "Done").clicked() {
                *act = Some(Act::Close);
            }
        });
    });
}

fn badge(ui: &mut Ui, g: char, text: &str, color: egui::Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(g.to_string())
                .font(theme::icon_font(14.0))
                .color(color),
        );
        ui.label(RichText::new(text).color(color).strong());
    });
}
