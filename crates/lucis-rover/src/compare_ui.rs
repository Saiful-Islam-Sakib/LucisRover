//! Folder compare and sync. Two entry points share one state:
//! * "Compare folders…" opens a window with a diff tree, a sync mode and a preview of the
//!   planned actions;
//! * "Compare split panes" marks differences in place in both panes, with a bar above
//!   them that keeps the comparison in step with the folders the panes show.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::time::{Duration, Instant, SystemTime};

use egui::{Color32, FontId, Id, Modal, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::compare::{self, Action, Dir, Item, Mode, Options, Planned, Progress, State};
use lucis_rover_ops::exec::Policy;

use crate::app::App;
use crate::jobs::What;
use crate::search_ui::{ghost_button, primary_button};
use crate::theme::{self, Theme, glyph};

const ROW: f32 = 26.0;
/// Quiet time after the last change before the panes are compared again.
const SETTLE: Duration = Duration::from_millis(800);

/// Watches both compared folders (with subfolders) so the pane marks follow changes.
struct LiveWatch {
    roots: (PathBuf, PathBuf),
    _watchers: Vec<RecommendedWatcher>,
    events: Arc<AtomicU64>,
    seen: u64,
    /// When the latest change was noticed; cleared once a fresh compare starts.
    dirty_at: Option<Instant>,
}

impl LiveWatch {
    fn new(roots: (PathBuf, PathBuf), ctx: &egui::Context) -> Self {
        let events = Arc::new(AtomicU64::new(0));
        let watchers = [&roots.0, &roots.1]
            .into_iter()
            .filter_map(|root| {
                let (events, ctx) = (events.clone(), ctx.clone());
                let mut w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
                    if r.is_ok_and(|e| e.kind.is_access()) {
                        return;
                    }
                    events.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint_after(SETTLE);
                })
                .ok()?;
                w.watch(root, RecursiveMode::Recursive).ok()?;
                Some(w)
            })
            .collect();
        Self {
            roots,
            _watchers: watchers,
            events,
            seen: 0,
            dirty_at: None,
        }
    }

    /// True once changes have settled and the panes should be compared again.
    fn due(&mut self, ctx: &egui::Context) -> bool {
        let n = self.events.load(Ordering::Relaxed);
        if n != self.seen {
            self.seen = n;
            self.dirty_at = Some(Instant::now());
        }
        let Some(at) = self.dirty_at else {
            return false;
        };
        let quiet = at.elapsed();
        if quiet < SETTLE {
            ctx.request_repaint_after(SETTLE - quiet);
            return false;
        }
        true
    }
}

struct Scan {
    progress: Arc<Progress>,
    result: Arc<Mutex<Option<Vec<Item>>>>,
    started: Instant,
    roots: (PathBuf, PathBuf),
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

struct Preview {
    planned: Vec<Planned>,
    enabled: Vec<bool>,
}

pub(crate) struct Compare {
    left: String,
    right: String,
    opts: Options,
    scan: Option<Scan>,
    /// Roots the current `items` were compared from.
    roots: Option<(PathBuf, PathBuf)>,
    items: Vec<Item>,
    /// Lower-cased relative path → state, for marking the panes.
    index: HashMap<String, State>,
    done: Option<(usize, Duration)>,
    error: Option<String>,
    pub(crate) window: bool,
    pub(crate) inplace: bool,
    show_same: bool,
    collapsed: HashSet<PathBuf>,
    mode: Mode,
    preview: Option<Preview>,
    /// Compare again once the running sync job finishes.
    rescan_after_jobs: bool,
    live: Option<LiveWatch>,
    /// The running scan was started by a change on disk: keep showing the current marks.
    quiet_scan: bool,
}

impl Compare {
    fn new(left: Option<PathBuf>, right: Option<PathBuf>) -> Self {
        let s = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
        Self {
            left: s(left),
            right: s(right),
            opts: Options::default(),
            scan: None,
            roots: None,
            items: Vec::new(),
            index: HashMap::new(),
            done: None,
            error: None,
            window: false,
            inplace: false,
            show_same: false,
            collapsed: HashSet::new(),
            mode: Mode::TwoWay,
            preview: None,
            rescan_after_jobs: false,
            live: None,
            quiet_scan: false,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (l, r) = (
            PathBuf::from(self.left.trim()),
            PathBuf::from(self.right.trim()),
        );
        self.preview = None;
        self.error = None;
        self.quiet_scan = false;
        for (p, which) in [(&l, "left"), (&r, "right")] {
            if p.as_os_str().is_empty() || !p.is_dir() {
                self.error = Some(format!("The {which} folder doesn't exist."));
                self.scan = None;
                return;
            }
        }
        if l == r || l.starts_with(&r) || r.starts_with(&l) {
            self.error = Some("Pick two separate folders (not one inside the other).".into());
            self.scan = None;
            return;
        }
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, res, opts, ctx) = (progress.clone(), result.clone(), self.opts, ctx.clone());
        let (l2, r2) = (l.clone(), r.clone());
        std::thread::spawn(move || {
            if let Some(items) = compare::compare(&l2, &r2, &opts, &p) {
                *res.lock().expect("not poisoned") = Some(items);
                ctx.request_repaint();
            }
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
            roots: (l, r),
        });
    }

    fn poll(&mut self) {
        let Some(scan) = &self.scan else { return };
        let Some(items) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
        self.done = Some((items.len(), scan.started.elapsed()));
        self.roots = Some(scan.roots.clone());
        self.index = items.iter().map(|i| (key(&i.rel), i.state)).collect();
        // One-sided folders start collapsed: everything inside them says the same thing.
        self.collapsed = items
            .iter()
            .filter(|i| i.is_dir() && matches!(i.state, State::LeftOnly | State::RightOnly))
            .map(|i| i.rel.clone())
            .collect();
        self.items = items;
        self.scan = None;
    }

    fn counts(&self) -> [usize; 5] {
        let mut c = [0; 5];
        for i in self.items.iter().filter(|i| !i.is_dir()) {
            match i.state {
                State::LeftOnly => c[0] += 1,
                State::RightOnly => c[1] += 1,
                State::LeftNewer => c[2] += 1,
                State::RightNewer => c[3] += 1,
                State::Differ | State::Conflict => c[4] += 1,
                State::Same => {}
            }
        }
        c
    }

    fn differences(&self) -> usize {
        self.counts().iter().sum()
    }

    /// Shows the window again after a file diff opened from it; compares again if a file was
    /// saved there.
    pub(crate) fn reopen(&mut self, ctx: &egui::Context, rescan: bool) {
        self.window = true;
        if rescan {
            self.start(ctx);
        }
    }

    /// The comparison as seen from pane `side` showing `folder`.
    pub(crate) fn view(&self, side: usize, folder: Option<&Path>) -> Option<PaneView<'_>> {
        let (l, r) = self.roots.as_ref().filter(|_| self.inplace)?;
        let root = if side == 0 { l } else { r };
        folder.filter(|f| f.starts_with(root))?;
        Some(PaneView {
            root,
            index: &self.index,
            side,
        })
    }
}

fn key(rel: &Path) -> String {
    rel.to_string_lossy().to_lowercase()
}

pub(crate) struct PaneView<'a> {
    root: &'a Path,
    index: &'a HashMap<String, State>,
    side: usize,
}

impl PaneView<'_> {
    pub(crate) fn status(&self, path: &Path) -> Option<(State, usize)> {
        let rel = path.strip_prefix(self.root).ok()?;
        self.index.get(&key(rel)).map(|s| (*s, self.side))
    }
}

fn rgb(t: &Theme, dark: u32, light: u32) -> Color32 {
    let v = if t.dark { dark } else { light };
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub(crate) fn green(t: &Theme) -> Color32 {
    rgb(t, 0x73C991, 0x107C10)
}

pub(crate) fn red(t: &Theme) -> Color32 {
    rgb(t, 0xF47067, 0xC42B1C)
}

pub(crate) fn amber(t: &Theme) -> Color32 {
    rgb(t, 0xE2C08D, 0x895503)
}

fn blue(t: &Theme) -> Color32 {
    rgb(t, 0x6CB6FF, 0x0062C4)
}

/// Label and colour for an entry in pane `side` (0 = left).
fn pane_label(state: State, side: usize, t: &Theme) -> Option<(&'static str, Color32)> {
    let mine = |l: State, r: State| if side == 0 { l } else { r };
    Some(match state {
        State::Same => return None,
        s if s == mine(State::LeftOnly, State::RightOnly) => ("new", green(t)),
        s if s == mine(State::LeftNewer, State::RightNewer) => ("newer", green(t)),
        s if s == mine(State::RightNewer, State::LeftNewer) => ("older", amber(t)),
        State::Conflict => ("type", t.danger),
        _ => ("differs", amber(t)),
    })
}

/// Paints the compare mark ending at `right`; returns the width used.
pub(crate) fn badge(
    ui: &Ui,
    right: f32,
    y: f32,
    st: Option<(State, usize)>,
    is_dir: bool,
    t: &Theme,
) -> f32 {
    let Some((state, side)) = st else { return 0.0 };
    let Some((label, c)) = pane_label(state, side, t) else {
        return 0.0;
    };
    if is_dir && state == State::Differ {
        ui.painter()
            .circle_filled(Pos2::new(right - 4.0, y), 3.5, c);
        return 14.0;
    }
    pill(ui, right, y, label, c, t) + 6.0
}

fn pill(ui: &Ui, right: f32, y: f32, label: &str, c: Color32, t: &Theme) -> f32 {
    let font = FontId::proportional(t.font - 3.0);
    let g = theme::galley(ui, label, font, c, f32::INFINITY);
    let size = Vec2::new(g.size().x + 12.0, 17.0);
    let r = Rect::from_min_size(Pos2::new(right - size.x, y - size.y / 2.0), size);
    ui.painter()
        .rect_filled(r, t.round(5.0, size.y), c.gamma_multiply(0.16));
    ui.painter().galley(r.center() - g.size() / 2.0, g, c);
    size.x
}

impl App {
    fn compare_roots(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let cur = |s| self.current(s).filter(|p| p.is_dir());
        if self.split {
            (cur(0), cur(1))
        } else {
            (cur(self.active), None)
        }
    }

    /// "Compare folders…": opens the compare window, prefilled from the panes.
    pub(crate) fn open_compare(&mut self) {
        if let Some(c) = &mut self.compare {
            c.window = true;
            return;
        }
        let (l, r) = self.compare_roots();
        let mut c = Compare::new(l, r);
        c.window = true;
        if !c.left.is_empty() && !c.right.is_empty() {
            c.start(&self.ctx);
        }
        self.compare = Some(c);
    }

    /// "Compare split panes": marks differences between the two panes (toggles).
    pub(crate) fn toggle_compare_panes(&mut self) {
        if let Some(c) = &mut self.compare
            && c.inplace
        {
            c.inplace = false;
            if !c.window {
                self.compare = None;
            }
            return;
        }
        if !self.split {
            self.notify("Turn on split view (two panes) to compare them.");
            return;
        }
        let (l, r) = self.compare_roots();
        let c = self
            .compare
            .get_or_insert_with(|| Compare::new(l.clone(), r.clone()));
        c.inplace = true;
        c.left = l.map(|p| p.display().to_string()).unwrap_or_default();
        c.right = r.map(|p| p.display().to_string()).unwrap_or_default();
        c.start(&self.ctx);
    }

    /// Per-frame upkeep: results, following the panes, rescanning after a sync.
    pub(crate) fn compare_tick(&mut self) {
        let busy = self.ops.active().next().is_some();
        let split = self.split;
        let (l, r) = self.compare_roots();
        let Some(c) = &mut self.compare else { return };
        c.poll();
        if c.scan.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(150));
        }
        if c.inplace && !split {
            c.inplace = false;
            if !c.window {
                self.compare = None;
                return;
            }
        }
        // Follow changes on disk while the panes are marked.
        let roots = c.roots.clone().filter(|_| c.inplace);
        if roots.as_ref() != c.live.as_ref().map(|w| &w.roots) {
            c.live = roots.map(|r| LiveWatch::new(r, &self.ctx));
        }
        if let Some(w) = &mut c.live
            && c.scan.is_none()
            && c.preview.is_none()
            && !busy
            && w.due(&self.ctx)
        {
            w.dirty_at = None;
            c.start(&self.ctx);
            c.quiet_scan = true;
        }
        if c.rescan_after_jobs && !busy {
            c.rescan_after_jobs = false;
            c.start(&self.ctx);
        }
        if c.inplace
            && !c.window
            && let (Some(l), Some(r)) = (l, r)
        {
            let (ls, rs) = (l.display().to_string(), r.display().to_string());
            if ls != c.left || rs != c.right {
                c.left = ls;
                c.right = rs;
                c.start(&self.ctx);
            }
        }
    }

    /// The bar above split panes while they're being compared.
    pub(crate) fn compare_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let t = Theme::get(ui.ctx());
        let Some(c) = &mut self.compare else { return };
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(6.0, 3.0)),
            t.round(6.0, 30.0),
            t.hover,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(14.0, 3.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        theme::paint_glyph(
            ui,
            Pos2::new(ui.cursor().left() + 8.0, rect.center().y),
            glyph::COMPARE,
            14.0,
            t.accent,
        );
        ui.add_space(22.0);
        let mut close = false;
        let mut open = false;
        if c.scan.is_some() && !c.quiet_scan {
            ui.add(egui::Spinner::new().size(14.0));
            ui.label(RichText::new("Comparing the two panes…").color(t.muted));
        } else if let Some(e) = &c.error {
            ui.label(RichText::new(e).color(t.warn));
        } else {
            let [lo, ro, ln, rn, d] = c.counts();
            if lo + ro + ln + rn + d == 0 {
                ui.label(RichText::new("The two panes match").color(green(&t)));
            } else {
                for (n, label, col) in [
                    (lo, "only left", green(&t)),
                    (ro, "only right", blue(&t)),
                    (ln, "newer left", green(&t)),
                    (rn, "newer right", blue(&t)),
                    (d, "differ", amber(&t)),
                ] {
                    if n > 0 {
                        ui.label(RichText::new(format!("{n} {label}")).color(col));
                        ui.add_space(6.0);
                    }
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if small_button(ui, &t, glyph::CLOSE, "Stop comparing").clicked() {
                close = true;
            }
            if small_button(ui, &t, glyph::REFRESH, "Compare again").clicked() {
                c.start(ui.ctx());
            }
            if c.scan.is_none()
                && ui
                    .add(egui::Button::new(theme::mi("Sync…")))
                    .on_hover_text("Review the differences and sync the panes")
                    .clicked()
            {
                open = true;
            }
        });
        if close {
            self.toggle_compare_panes();
        } else if open && let Some(c) = &mut self.compare {
            c.window = true;
        }
    }

    pub(crate) fn compare_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(c) = &mut self.compare else { return };
        if !c.window {
            return;
        }
        let mut close = false;
        let mut open_file: Option<PathBuf> = None;
        let mut sync: Option<Vec<lucis_rover_ops::step::Step>> = None;
        let r = Modal::new(Id::unique("compare-folders")).show(ctx, |ui| {
            ui.set_width(940.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(glyph::COMPARE.to_string())
                        .font(theme::icon_font(18.0))
                        .color(t.accent),
                );
                ui.add_space(4.0);
                ui.heading(if c.preview.is_some() {
                    "Review sync"
                } else {
                    "Compare folders"
                });
            });
            ui.add_space(8.0);
            if c.preview.is_some() {
                preview(ui, c, &t, &mut sync);
            } else {
                paths_row(ui, c, &t);
                ui.add_space(8.0);
                options_row(ui, c, &t);
                ui.add_space(8.0);
                if let Some(scan) = &c.scan {
                    scanning(ui, scan, &t);
                } else if let Some(e) = &c.error {
                    message(ui, &t, "Can't compare", e);
                } else if c.done.is_none() {
                    message(
                        ui,
                        &t,
                        "Pick two folders",
                        "Type or paste the folders to compare, then press Compare.",
                    );
                } else if c.differences() == 0 && !c.show_same {
                    let (n, took) = c.done.unwrap_or_default();
                    message(
                        ui,
                        &t,
                        "The folders match",
                        &format!("{n} items compared in {:.1} s", took.as_secs_f32()),
                    );
                } else {
                    tree(ui, c, &t, &mut open_file);
                }
                ui.add_space(10.0);
                footer(ui, c, &t, &mut close);
            }
        });
        if let Some(rel) = open_file
            && let Some((l, r)) = c.roots.clone()
        {
            // The compare window is modal, so step aside while the files are compared.
            c.window = false;
            self.compare_files_for(l.join(&rel), r.join(&rel), true);
            return;
        }
        if close || (r.should_close() && c.preview.is_none()) {
            c.window = false;
            if !c.inplace {
                self.compare = None;
            }
            return;
        }
        if r.should_close() {
            c.preview = None;
        }
        if let Some(steps) = sync {
            let (l, r) = c.roots.clone().unwrap_or_default();
            let count = steps.len();
            c.preview = None;
            c.rescan_after_jobs = true;
            if count > 0 {
                self.start_steps(
                    What::Sync {
                        left: l,
                        right: r,
                        count,
                    },
                    steps,
                    Policy::Overwrite,
                );
            }
        }
    }
}

fn small_button(ui: &mut Ui, t: &Theme, g: char, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, t.round(5.0, 26.0), t.hover);
    }
    theme::paint_glyph(
        ui,
        rect.center(),
        g,
        12.0,
        if resp.hovered() { t.text } else { t.muted },
    );
    resp.on_hover_text(tip)
}

fn paths_row(ui: &mut Ui, c: &mut Compare, t: &Theme) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 150.0) / 2.0;
        let field = |ui: &mut Ui, s: &mut String, hint: &str| {
            ui.add(
                egui::TextEdit::singleline(s)
                    .hint_text(hint)
                    .desired_width(w)
                    .margin(egui::Margin::symmetric(8, 6)),
            )
        };
        let a = field(ui, &mut c.left, "Left folder");
        if small_button(ui, t, glyph::SWAP, "Swap sides").clicked() {
            std::mem::swap(&mut c.left, &mut c.right);
            c.start(ui.ctx());
        }
        let b = field(ui, &mut c.right, "Right folder");
        let enter =
            (a.lost_focus() || b.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ghost_button(ui, t, Some(glyph::COMPARE), "Compare", false).clicked() || enter {
            c.start(ui.ctx());
        }
    });
}

fn options_row(ui: &mut Ui, c: &mut Compare, t: &Theme) {
    ui.horizontal(|ui| {
        let before = c.opts;
        ui.checkbox(&mut c.opts.content, "Compare file contents")
            .on_hover_text(
                "Reads same-size files to be sure they're identical. Slower, but exact; \
                 otherwise size and modified time decide.",
            );
        ui.add_space(8.0);
        ui.checkbox(
            &mut c.opts.include_hidden,
            "Include hidden and system files",
        );
        ui.add_space(8.0);
        ui.checkbox(&mut c.show_same, "Show identical items");
        if before != c.opts && c.done.is_some() {
            c.start(ui.ctx());
        }
        if c.scan.is_none() && c.done.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let [lo, ro, ln, rn, d] = c.counts();
                for (n, label, col) in [
                    (d, "differ", amber(t)),
                    (rn, "newer right", blue(t)),
                    (ln, "newer left", green(t)),
                    (ro, "only right", blue(t)),
                    (lo, "only left", green(t)),
                ] {
                    if n > 0 {
                        pill_widget(ui, &format!("{n} {label}"), col, t);
                    }
                }
            });
        }
    });
}

fn pill_widget(ui: &mut Ui, label: &str, c: Color32, t: &Theme) {
    let font = FontId::proportional(t.font - 2.5);
    let w = theme::galley(ui, label, font, c, f32::INFINITY).size().x + 14.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 20.0), Sense::hover());
    pill(ui, rect.right(), rect.center().y, label, c, t);
}

fn scanning(ui: &mut Ui, scan: &Scan, t: &Theme) {
    let p = &scan.progress;
    let n = p.files_seen.load(Ordering::Relaxed);
    let (done, total) = (
        p.bytes_done.load(Ordering::Relaxed),
        p.bytes_total.load(Ordering::Relaxed),
    );
    let mut label = format!("Comparing… {n} items looked at");
    if total > 0 {
        label.push_str(&format!(
            " · {} of {} read",
            format_size(done),
            format_size(total)
        ));
    }
    card(ui, t, 160.0, |ui| {
        ui.add_space(50.0);
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 360.0).max(0.0) / 2.0);
                ui.add(egui::Spinner::new());
                ui.label(RichText::new(label).color(t.text));
            });
        });
    });
}

fn message(ui: &mut Ui, t: &Theme, title: &str, sub: &str) {
    card(ui, t, 160.0, |ui| {
        ui.add_space(52.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).size(t.label() + 3.0));
            ui.label(RichText::new(sub).color(t.muted));
        });
    });
}

/// Rows of the diff tree after filtering and collapsing.
fn visible(c: &Compare) -> Vec<usize> {
    let mut out = Vec::new();
    let mut hidden: Option<&Path> = None;
    for (i, it) in c.items.iter().enumerate() {
        if hidden.is_some_and(|h| it.rel.starts_with(h)) {
            continue;
        }
        hidden = None;
        if it.state.is_same() && !c.show_same {
            if it.is_dir() {
                hidden = Some(&it.rel);
            }
            continue;
        }
        out.push(i);
        if it.is_dir() && c.collapsed.contains(&it.rel) {
            hidden = Some(&it.rel);
        }
    }
    out
}

fn tree(ui: &mut Ui, c: &mut Compare, t: &Theme, open_file: &mut Option<PathBuf>) {
    let rows = visible(c);
    let (l, r) = c.roots.clone().unwrap_or_default();
    card(ui, t, 0.0, |ui| {
        let w = ui.available_width();
        let info_w = 168.0;
        let state_w = 104.0;
        let name_w = w - 2.0 * info_w - state_w;
        // Header.
        let (hr, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
        let small = FontId::proportional(t.font - 2.0);
        let head = |x: f32, s: &str| {
            theme::paint_text(
                ui,
                Rect::from_x_y_ranges(x..=x + info_w + name_w, hr.y_range()),
                s,
                small.clone(),
                t.muted,
                false,
            );
        };
        head(hr.left() + 6.0, "Name");
        head(hr.left() + name_w, &format!("Left · {}", short(&l)));
        head(
            hr.left() + name_w + info_w + state_w,
            &format!("Right · {}", short(&r)),
        );
        ui.painter()
            .hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, t.line));
        let mut toggle: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .max_height(380.0)
            .auto_shrink([false, true])
            .show_rows(ui, ROW, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for &i in &rows[range] {
                    let it = &c.items[i];
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, t.round(4.0, ROW), t.hover);
                    }
                    let y = rect.center().y;
                    let mut x = rect.left() + 6.0 + it.depth as f32 * 16.0;
                    if it.is_dir() {
                        let open = !c.collapsed.contains(&it.rel);
                        theme::paint_glyph(
                            ui,
                            Pos2::new(x + 6.0, y),
                            if open {
                                glyph::CHEVRON_DOWN
                            } else {
                                glyph::CHEVRON_RIGHT
                            },
                            8.0,
                            t.muted,
                        );
                        if resp.clicked() {
                            toggle = Some(it.rel.clone());
                        }
                    }
                    x += 16.0;
                    theme::paint_glyph(
                        ui,
                        Pos2::new(x + 8.0, y),
                        if it.is_dir() {
                            glyph::FOLDER_FILL
                        } else {
                            glyph::DOCUMENT
                        },
                        14.0,
                        if it.is_dir() { t.folder } else { t.muted },
                    );
                    x += 24.0;
                    let font = FontId::proportional(t.font - 0.5);
                    let name_color = if it.state.is_same() { t.muted } else { t.text };
                    theme::paint_text(
                        ui,
                        Rect::from_x_y_ranges(x..=rect.left() + name_w - 8.0, rect.y_range()),
                        &it.name(),
                        font,
                        name_color,
                        false,
                    );
                    let mut ix = rect.left() + name_w;
                    for m in [it.left, it.right] {
                        let text = m
                            .map(|m| {
                                let date = m.modified.map(fmt_time).unwrap_or_default();
                                if m.is_dir {
                                    date
                                } else {
                                    format!("{}  {date}", format_size(m.size))
                                }
                            })
                            .unwrap_or_else(|| "—".into());
                        theme::paint_text(
                            ui,
                            Rect::from_x_y_ranges(ix..=ix + info_w - 8.0, rect.y_range()),
                            &text,
                            small.clone(),
                            if m.is_some() { t.muted } else { t.faint },
                            false,
                        );
                        ix += info_w + state_w;
                    }
                    let (label, col) = state_label(it.state, t);
                    let center = rect.left() + name_w + info_w + state_w / 2.0;
                    let pw = theme::galley(
                        ui,
                        label,
                        FontId::proportional(t.font - 3.0),
                        col,
                        f32::INFINITY,
                    )
                    .size()
                    .x + 12.0;
                    pill(ui, center + pw / 2.0, y, label, col, t);
                    let both_files =
                        matches!((it.left, it.right), (Some(a), Some(b)) if !a.is_dir && !b.is_dir);
                    if both_files && resp.double_clicked() {
                        *open_file = Some(it.rel.clone());
                    }
                    resp.on_hover_text(if both_files {
                        format!("{}\nDouble-click to compare the contents", it.rel.display())
                    } else {
                        it.rel.display().to_string()
                    });
                }
            });
        if let Some(p) = toggle
            && !c.collapsed.remove(&p)
        {
            c.collapsed.insert(p);
        }
    });
}

fn state_label(s: State, t: &Theme) -> (&'static str, Color32) {
    match s {
        State::Same => ("same", t.faint),
        State::LeftOnly => ("◀ only left", green(t)),
        State::RightOnly => ("only right ▶", blue(t)),
        State::LeftNewer => ("◀ newer", green(t)),
        State::RightNewer => ("newer ▶", blue(t)),
        State::Differ => ("differs", amber(t)),
        State::Conflict => ("file ≠ folder", t.danger),
    }
}

fn short(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn fmt_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn footer(ui: &mut Ui, c: &mut Compare, t: &Theme, close: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Sync").color(t.muted));
        egui::ComboBox::from_id_salt("compare-mode")
            .selected_text(c.mode.label())
            .width(240.0)
            .show_ui(ui, |ui| {
                for m in Mode::ALL {
                    ui.selectable_value(&mut c.mode, m, m.label())
                        .on_hover_text(m.help());
                }
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ghost_button(ui, t, None, "Close", false).clicked() {
                *close = true;
            }
            ui.add_space(6.0);
            let ok = c.scan.is_none() && c.done.is_some() && c.error.is_none();
            let r = ui.add_enabled_ui(ok, |ui| primary_button(ui, t, glyph::SYNC, "Preview sync…"));
            if ok && r.inner.clicked() {
                let planned = compare::plan(&c.items, c.mode);
                c.preview = Some(Preview {
                    enabled: vec![true; planned.len()],
                    planned,
                });
            }
        });
    });
    ui.label(
        RichText::new(c.mode.help())
            .color(t.muted)
            .size(t.font - 1.5),
    );
}

fn preview(
    ui: &mut Ui,
    c: &mut Compare,
    t: &Theme,
    sync: &mut Option<Vec<lucis_rover_ops::step::Step>>,
) {
    let (l, r) = c.roots.clone().unwrap_or_default();
    let mode = c.mode;
    let items = &c.items;
    let Some(p) = &mut c.preview else { return };
    let (mut copy_n, mut copy_b, mut trash_n) = (0, 0, 0);
    for (pl, &on) in p.planned.iter().zip(&p.enabled) {
        if !on {
            continue;
        }
        let it = &items[pl.item];
        match pl.action {
            Action::Copy(d) => {
                copy_n += 1;
                let m = if d == Dir::LeftToRight {
                    it.left
                } else {
                    it.right
                };
                copy_b += m.map_or(0, |m| m.size);
            }
            Action::Trash(_) => trash_n += 1,
        }
    }
    ui.label(
        RichText::new(format!(
            "{} · {}  ⇄  {}",
            mode.label(),
            l.display(),
            r.display()
        ))
        .color(t.muted),
    );
    ui.add_space(8.0);
    let mut back = false;
    if p.planned.is_empty() {
        message(
            ui,
            t,
            "Nothing to do",
            "This sync mode wouldn't change anything.",
        );
    } else {
        card(ui, t, 0.0, |ui| {
            let w = ui.available_width();
            egui::ScrollArea::vertical()
                .max_height(400.0)
                .auto_shrink([false, true])
                .show_rows(ui, ROW, p.planned.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for k in range {
                        let pl = p.planned[k];
                        let it = &items[pl.item];
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(w, ROW), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, t.round(4.0, ROW), t.hover);
                        }
                        let check = Rect::from_min_size(
                            rect.min + Vec2::new(6.0, 0.0),
                            Vec2::new(24.0, ROW),
                        );
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(check));
                        child.checkbox(&mut p.enabled[k], "");
                        if resp.clicked() {
                            p.enabled[k] = !p.enabled[k];
                        }
                        let (label, col) = match pl.action {
                            Action::Copy(Dir::LeftToRight) => ("Copy to right ▶", blue(t)),
                            Action::Copy(Dir::RightToLeft) => ("◀ Copy to left", green(t)),
                            Action::Trash(Dir::LeftToRight) => ("Recycle on right", t.danger),
                            Action::Trash(Dir::RightToLeft) => ("Recycle on left", t.danger),
                        };
                        let pw = theme::galley(
                            ui,
                            label,
                            FontId::proportional(t.font - 3.0),
                            col,
                            f32::INFINITY,
                        )
                        .size()
                        .x + 12.0;
                        pill(ui, rect.left() + 40.0 + pw, rect.center().y, label, col, t);
                        let on = p.enabled[k];
                        let path =
                            it.rel.display().to_string() + if it.is_dir() { "\\" } else { "" };
                        theme::paint_text(
                            ui,
                            Rect::from_x_y_ranges(
                                rect.left() + 170.0..=rect.right() - 110.0,
                                rect.y_range(),
                            ),
                            &path,
                            FontId::proportional(t.font - 0.5),
                            if on { t.text } else { t.faint },
                            false,
                        );
                        let size = match pl.action {
                            Action::Copy(d) if !it.is_dir() => {
                                let m = if d == Dir::LeftToRight {
                                    it.left
                                } else {
                                    it.right
                                };
                                m.map(|m| format_size(m.size)).unwrap_or_default()
                            }
                            _ => String::new(),
                        };
                        theme::paint_text(
                            ui,
                            Rect::from_x_y_ranges(
                                rect.right() - 104.0..=rect.right() - 8.0,
                                rect.y_range(),
                            ),
                            &size,
                            FontId::proportional(t.font - 2.0),
                            t.muted,
                            true,
                        );
                    }
                });
        });
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let mut parts = Vec::new();
        if copy_n > 0 {
            parts.push(format!("{copy_n} to copy ({})", format_size(copy_b)));
        }
        if trash_n > 0 {
            parts.push(format!("{trash_n} to the Recycle Bin"));
        }
        if !parts.is_empty() {
            ui.label(RichText::new(parts.join(" · ")).color(t.muted));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ok = copy_n + trash_n > 0;
            let go = ui.add_enabled_ui(ok, |ui| primary_button(ui, t, glyph::SYNC, "Sync now"));
            if ok && go.inner.clicked() {
                *sync = Some(compare::steps(items, &p.planned, &p.enabled, &l, &r));
            }
            ui.add_space(6.0);
            if ghost_button(ui, t, Some(glyph::BACK), "Back", false).clicked() {
                back = true;
            }
        });
    });
    if back {
        c.preview = None;
    }
}

fn card(ui: &mut Ui, t: &Theme, min_h: f32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius())
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(min_h);
            add(ui);
        });
}
