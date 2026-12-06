//! "Compare files": two files side by side, Beyond Compare style. Lines are aligned, changed
//! blocks are coloured with the changed words highlighted, syntax colours are kept, and each
//! block can be copied to the other side and saved (encoding and line endings preserved).
//! Binary files get an aligned hex view with the differing bytes marked.

use lucis_rover_ops::osfs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, FontId, Id, Key, Layout, Modal, Modifiers, Pos2, Rect, RichText, Sense, Stroke,
    Ui, UiBuilder, Vec2,
};
use lucis_rover_core::format::{format_size, format_time};
use lucis_rover_ops::textdiff::{self, Diff, Kind, Options, Text};

use crate::app::App;
use crate::compare_ui::{amber, green, red};
use crate::highlight::{self, Span};
use crate::search_ui::{ghost_button, primary_button};
use crate::theme::{self, Theme, glyph};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Unchanged lines kept around each block when only differences are shown.
const CONTEXT: usize = 3;
const HEX_ROW: usize = 16;
const OVERVIEW_W: f32 = 12.0;

struct File {
    path: PathBuf,
    text: Text,
    spans: Vec<Vec<Span>>,
    size: u64,
    modified: Option<SystemTime>,
    dirty: bool,
}

#[derive(Clone, Copy)]
enum Disp {
    Row(usize),
    /// Hidden unchanged rows: (first row, count).
    Gap(usize, usize),
}

struct TextView {
    files: [File; 2],
    diff: Diff,
    disp: Vec<Disp>,
    /// Display index of every row (a hidden row maps to its gap).
    disp_of_row: Vec<usize>,
    /// Longest line, in characters, for sideways scrolling.
    widest: usize,
}

struct Binary {
    data: [Vec<u8>; 2],
    meta: [(u64, Option<SystemTime>); 2],
    /// Hex rows containing a difference.
    diff_rows: Vec<usize>,
    differing: u64,
    first: Option<usize>,
}

enum Loaded {
    Text(Box<[File; 2]>, Diff),
    Binary(Binary),
    Error(String),
}

enum Content {
    Empty,
    Loading(Arc<Mutex<Option<Loaded>>>),
    Text(Box<TextView>),
    Binary(Binary),
    Error(String),
}

struct Snap {
    lines: [Vec<String>; 2],
    spans: [Vec<Vec<Span>>; 2],
    dirty: [bool; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Close,
    Reload,
}

pub(crate) struct FileDiff {
    paths: [String; 2],
    content: Content,
    opts: Options,
    only_diffs: bool,
    expanded: HashSet<usize>,
    /// Current block (text) or difference row index (binary).
    current: Option<usize>,
    /// Display row to scroll to next frame.
    jump: Option<usize>,
    hscroll: f32,
    undo: Vec<Snap>,
    confirm: Option<Pending>,
    status: Option<String>,
    /// Opened from "Compare folders": go back there when closed.
    pub(crate) back_to_compare: bool,
    /// A file was saved, so a folder comparison is out of date.
    pub(crate) saved: bool,
}

enum Act {
    Next,
    Prev,
    Copy(usize, bool),
    Undo,
    Save(usize),
    SaveAll,
    Expand(usize),
    JumpTo(usize),
    Rediff,
    Reload,
    Swap,
    Close,
}

impl FileDiff {
    fn new(a: Option<PathBuf>, b: Option<PathBuf>, ctx: &egui::Context) -> Self {
        let s = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
        let mut d = Self {
            paths: [s(a), s(b)],
            content: Content::Empty,
            opts: Options::default(),
            only_diffs: false,
            expanded: HashSet::new(),
            current: None,
            jump: None,
            hscroll: 0.0,
            undo: Vec::new(),
            confirm: None,
            status: None,
            back_to_compare: false,
            saved: false,
        };
        if d.paths.iter().all(|p| !p.trim().is_empty()) {
            d.load(ctx);
        }
        d
    }

    fn dirty(&self) -> bool {
        matches!(&self.content, Content::Text(v) if v.files.iter().any(|f| f.dirty))
    }

    fn load(&mut self, ctx: &egui::Context) {
        let paths = self
            .paths
            .clone()
            .map(|p| PathBuf::from(p.trim().trim_matches('"')));
        let slot = Arc::new(Mutex::new(None));
        let (out, opts, dark, ctx) = (slot.clone(), self.opts, Theme::get(ctx).dark, ctx.clone());
        std::thread::spawn(move || {
            let r = load(&paths, opts, dark);
            *out.lock().expect("not poisoned") = Some(r);
            ctx.request_repaint();
        });
        self.content = Content::Loading(slot);
        self.undo.clear();
        self.current = None;
        self.expanded.clear();
        self.hscroll = 0.0;
        self.status = None;
    }

    fn poll(&mut self) {
        let Content::Loading(slot) = &self.content else {
            return;
        };
        let Some(r) = slot.lock().expect("not poisoned").take() else {
            return;
        };
        self.content = match r {
            Loaded::Text(files, diff) => {
                let mut v = TextView {
                    files: *files,
                    diff,
                    disp: Vec::new(),
                    disp_of_row: Vec::new(),
                    widest: 0,
                };
                v.rebuild(self.only_diffs, &self.expanded);
                Content::Text(Box::new(v))
            }
            Loaded::Binary(b) => Content::Binary(b),
            Loaded::Error(e) => Content::Error(e),
        };
        self.jump_to(0);
    }

    /// Moves to block `i` (or the first difference) and scrolls it into view.
    fn jump_to(&mut self, i: usize) {
        match &self.content {
            Content::Text(v) if !v.diff.hunks.is_empty() => {
                let i = i.min(v.diff.hunks.len() - 1);
                self.current = Some(i);
                self.jump = Some(v.disp_of_row[v.diff.hunks[i].rows.start]);
            }
            Content::Binary(b) if !b.diff_rows.is_empty() => {
                let i = i.min(b.diff_rows.len() - 1);
                self.current = Some(i);
                self.jump = Some(b.diff_rows[i]);
            }
            _ => self.current = None,
        }
    }

    fn count(&self) -> usize {
        match &self.content {
            Content::Text(v) => v.diff.hunks.len(),
            Content::Binary(b) => b.diff_rows.len(),
            _ => 0,
        }
    }

    fn rediff(&mut self) {
        if let Content::Text(v) = &mut self.content {
            v.diff = textdiff::diff(&v.files[0].text.lines, &v.files[1].text.lines, &self.opts);
            v.rebuild(self.only_diffs, &self.expanded);
            let n = v.diff.hunks.len();
            self.current = self.current.filter(|_| n > 0).map(|c| c.min(n - 1));
        }
    }

    fn copy(&mut self, h: usize, to_right: bool) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let Some(hunk) = v.diff.hunks.get(h).cloned() else {
            return;
        };
        let target = usize::from(to_right);
        if v.files[target].text.lossy {
            self.status = Some(
                "That file has characters that can't be saved back unchanged, so it's read-only."
                    .into(),
            );
            return;
        }
        self.undo.push(Snap {
            lines: [0, 1].map(|k| v.files[k].text.lines.clone()),
            spans: [0, 1].map(|k| v.files[k].spans.clone()),
            dirty: [0, 1].map(|k| v.files[k].dirty),
        });
        let [l, r] = &mut v.files;
        textdiff::copy_hunk(&mut l.text.lines, &mut r.text.lines, &hunk, to_right);
        if to_right {
            let src = l.spans[hunk.left.clone()].to_vec();
            r.spans.splice(hunk.right.clone(), src);
        } else {
            let src = r.spans[hunk.right.clone()].to_vec();
            l.spans.splice(hunk.left.clone(), src);
        }
        v.files[target].dirty = true;
        self.rediff();
        // Stay on the next block where this one was.
        if let Content::Text(v) = &self.content
            && !v.diff.hunks.is_empty()
        {
            self.current = Some(h.min(v.diff.hunks.len() - 1));
        }
    }

    fn undo(&mut self) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let Some(s) = self.undo.pop() else { return };
        let [l0, l1] = s.lines;
        let [s0, s1] = s.spans;
        for (f, (lines, spans, dirty)) in v
            .files
            .iter_mut()
            .zip([(l0, s0, s.dirty[0]), (l1, s1, s.dirty[1])])
        {
            f.text.lines = lines;
            f.spans = spans;
            f.dirty = dirty;
        }
        self.rediff();
    }

    fn save(&mut self, side: usize) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let f = &mut v.files[side];
        if !f.dirty {
            return;
        }
        // Don't overwrite changes made by another program since the file was opened.
        let now = osfs::metadata(&f.path).and_then(|m| m.modified()).ok();
        if now.is_some() && now != f.modified {
            self.status = Some(format!(
                "{} was changed by another program after it was opened. Reload it before saving.",
                name(&f.path)
            ));
            return;
        }
        match osfs::write(&f.path, textdiff::encode(&f.text)) {
            Ok(()) => {
                f.dirty = false;
                let md = osfs::metadata(&f.path).ok();
                f.modified = md.as_ref().and_then(|m| m.modified().ok());
                f.size = md.map_or(f.size, |m| m.len());
                self.saved = true;
                self.status = Some(format!("Saved {}", name(&f.path)));
            }
            Err(e) => self.status = Some(format!("Couldn't save {}: {e}", name(&f.path))),
        }
    }
}

impl TextView {
    fn rebuild(&mut self, only_diffs: bool, expanded: &HashSet<usize>) {
        let rows = &self.diff.rows;
        let mut keep = vec![!only_diffs || self.diff.hunks.is_empty(); rows.len()];
        if !keep.first().copied().unwrap_or(true) {
            for h in &self.diff.hunks {
                let a = h.rows.start.saturating_sub(CONTEXT);
                let b = (h.rows.end + CONTEXT).min(rows.len());
                keep[a..b].iter_mut().for_each(|k| *k = true);
            }
        }
        self.disp.clear();
        self.disp_of_row = vec![0; rows.len()];
        let mut i = 0;
        while i < rows.len() {
            if keep[i] {
                self.disp_of_row[i] = self.disp.len();
                self.disp.push(Disp::Row(i));
                i += 1;
                continue;
            }
            let start = i;
            while i < rows.len() && !keep[i] {
                i += 1;
            }
            if expanded.contains(&start) {
                for r in start..i {
                    self.disp_of_row[r] = self.disp.len();
                    self.disp.push(Disp::Row(r));
                }
            } else {
                self.disp_of_row[start..i].fill(self.disp.len());
                self.disp.push(Disp::Gap(start, i - start));
            }
        }
        self.widest = self
            .files
            .iter()
            .flat_map(|f| f.text.lines.iter())
            .map(|l| l.chars().count() + 3 * l.matches('\t').count())
            .max()
            .unwrap_or(0);
    }
}

fn name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn load(paths: &[PathBuf; 2], opts: Options, dark: bool) -> Loaded {
    let mut raw = Vec::new();
    for p in paths {
        let md = match osfs::metadata(p) {
            Ok(m) => m,
            Err(e) => return Loaded::Error(format!("Can't open {}: {e}", p.display())),
        };
        if md.is_dir() {
            return Loaded::Error(format!(
                "{} is a folder. Use \"Compare folders\" for folders.",
                p.display()
            ));
        }
        if md.len() > MAX_BYTES {
            return Loaded::Error(format!(
                "{} is {}, too big to compare here (the limit is 64 MB).",
                name(p),
                format_size(md.len())
            ));
        }
        match osfs::read(p) {
            Ok(b) => raw.push((b, md.len(), md.modified().ok())),
            Err(e) => return Loaded::Error(format!("Can't read {}: {e}", p.display())),
        }
    }
    let Ok([(a, sa, ma), (b, sb, mb)]) = <[_; 2]>::try_from(raw) else {
        return Loaded::Error("Pick two files.".into());
    };
    if textdiff::is_binary(&a) || textdiff::is_binary(&b) {
        return Loaded::Binary(Binary::new([a, b], [(sa, ma), (sb, mb)]));
    }
    let file = |p: &Path, bytes: &[u8], size, modified| {
        let text = textdiff::decode(bytes);
        let spans = highlight::line_spans(p, &text.lines, dark)
            .unwrap_or_else(|| vec![Vec::new(); text.lines.len()]);
        File {
            path: p.to_path_buf(),
            text,
            spans,
            size,
            modified,
            dirty: false,
        }
    };
    let files = [file(&paths[0], &a, sa, ma), file(&paths[1], &b, sb, mb)];
    let diff = textdiff::diff(&files[0].text.lines, &files[1].text.lines, &opts);
    Loaded::Text(Box::new(files), diff)
}

impl Binary {
    fn new(data: [Vec<u8>; 2], meta: [(u64, Option<SystemTime>); 2]) -> Self {
        let [a, b] = &data;
        let n = a.len().max(b.len());
        let mut diff_rows = Vec::new();
        let mut differing = 0u64;
        for row in 0..n.div_ceil(HEX_ROW) {
            let r = row * HEX_ROW..((row + 1) * HEX_ROW).min(n);
            let d = r.filter(|&i| a.get(i) != b.get(i)).count();
            if d > 0 {
                differing += d as u64;
                diff_rows.push(row);
            }
        }
        let first = textdiff::first_difference(a, b);
        Self {
            data,
            meta,
            diff_rows,
            differing,
            first,
        }
    }

    fn rows(&self) -> usize {
        self.data[0].len().max(self.data[1].len()).div_ceil(HEX_ROW)
    }
}

impl App {
    /// "Compare files": two selected files, one selected in each pane, a file and its namesake in
    /// the other pane, or the file picked earlier with "Compare files" and the selected one.
    pub(crate) fn compare_files(&mut self, s: usize) {
        let files = |side: usize| -> Vec<PathBuf> {
            self.pane(side)
                .selected_entries()
                .filter(|e| !e.is_dir)
                .map(|e| e.path.clone())
                .collect()
        };
        let mine = files(s);
        let other = if self.split { files(1 - s) } else { Vec::new() };
        let ordered = |a: PathBuf, b: PathBuf| if s == 0 { (a, b) } else { (b, a) };
        let pair = match (mine.as_slice(), other.as_slice()) {
            ([a, b], _) => Some((a.clone(), b.clone())),
            ([a], [b]) => Some(ordered(a.clone(), b.clone())),
            ([a], _) => {
                let twin = self
                    .split
                    .then(|| self.current(1 - s))
                    .flatten()
                    .and_then(|d| a.file_name().map(|n| d.join(n)))
                    .filter(|p| p.is_file() && p != a);
                if let Some(p) = self.diff_pick.take().filter(|p| p != a && p.is_file()) {
                    Some((p, a.clone()))
                } else if let Some(twin) = twin {
                    Some(ordered(a.clone(), twin))
                } else {
                    self.notify(format!(
                        "Picked \"{}\". Now right-click the second file and choose Compare with.",
                        name(a)
                    ));
                    self.diff_pick = Some(a.clone());
                    return;
                }
            }
            _ => None,
        };
        let (a, b) = pair.unzip();
        self.diff_pick = None;
        self.file_diff = Some(FileDiff::new(a, b, &self.ctx));
    }

    pub(crate) fn compare_files_for(&mut self, a: PathBuf, b: PathBuf, from_compare: bool) {
        let mut d = FileDiff::new(Some(a), Some(b), &self.ctx);
        d.back_to_compare = from_compare;
        self.file_diff = Some(d);
    }

    pub(crate) fn file_diff_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.file_diff else {
            return;
        };
        d.poll();
        let mut act = None;
        if d.confirm.is_none() && !ctx.egui_wants_keyboard_input() {
            ctx.input_mut(|i| {
                act = if i.consume_key(Modifiers::NONE, Key::F8)
                    || i.consume_key(Modifiers::ALT, Key::ArrowDown)
                {
                    Some(Act::Next)
                } else if i.consume_key(Modifiers::NONE, Key::F7)
                    || i.consume_key(Modifiers::ALT, Key::ArrowUp)
                {
                    Some(Act::Prev)
                } else if i.consume_key(Modifiers::COMMAND, Key::Z) {
                    Some(Act::Undo)
                } else if i.consume_key(Modifiers::COMMAND, Key::S) {
                    Some(Act::SaveAll)
                } else if i.consume_key(Modifiers::NONE, Key::Escape) {
                    Some(Act::Close)
                } else {
                    None
                };
            });
        }
        let mut open = true;
        egui::Window::new("Compare files")
            .id(Id::unique("file-diff"))
            .open(&mut open)
            .default_size([1240.0, 760.0])
            .min_size([720.0, 420.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| body(ui, d, &t, &mut act));
        if !open {
            act = Some(Act::Close);
        }
        if let Some(p) = d.confirm {
            let r = Modal::new(Id::unique("file-diff-confirm")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Save changes?");
                ui.add_space(6.0);
                ui.label("The files have changes that haven't been saved.");
                ui.add_space(12.0);
                let mut choice = None;
                ui.horizontal(|ui| {
                    if primary_button(ui, &t, glyph::CHECK, "Save").clicked() {
                        choice = Some(true);
                    }
                    if ghost_button(ui, &t, None, "Don't save", false).clicked() {
                        choice = Some(false);
                    }
                    if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                        d.confirm = None;
                    }
                });
                choice
            });
            if r.should_close() {
                d.confirm = None;
            }
            if let Some(save) = r.inner {
                if save {
                    d.save(0);
                    d.save(1);
                }
                d.confirm = None;
                if !d.dirty() || !save {
                    match p {
                        Pending::Close => return self.close_file_diff(),
                        Pending::Reload => {
                            d.load(ctx);
                        }
                    }
                }
            }
        }
        let Some(act) = act else { return };
        match act {
            Act::Next => {
                let n = d.count();
                if n > 0 {
                    d.jump_to(d.current.map_or(0, |c| (c + 1).min(n - 1)));
                }
            }
            Act::Prev => d.jump_to(d.current.map_or(0, |c| c.saturating_sub(1))),
            Act::Copy(h, to_right) => d.copy(h, to_right),
            Act::Undo => d.undo(),
            Act::Save(s) => d.save(s),
            Act::SaveAll => {
                d.save(0);
                d.save(1);
            }
            Act::Expand(start) => {
                d.expanded.insert(start);
                if let Content::Text(v) = &mut d.content {
                    v.rebuild(d.only_diffs, &d.expanded);
                }
            }
            Act::JumpTo(row) => d.jump = Some(row),
            Act::Rediff => {
                d.expanded.clear();
                d.rediff();
            }
            Act::Swap => {
                d.paths.swap(0, 1);
                if d.dirty() {
                    d.confirm = Some(Pending::Reload);
                } else {
                    d.load(ctx);
                }
            }
            Act::Reload => {
                if d.dirty() {
                    d.confirm = Some(Pending::Reload);
                } else {
                    d.load(ctx);
                }
            }
            Act::Close => {
                if d.dirty() {
                    d.confirm = Some(Pending::Close);
                } else {
                    self.close_file_diff();
                }
            }
        }
    }

    fn close_file_diff(&mut self) {
        let Some(d) = self.file_diff.take() else {
            return;
        };
        if d.back_to_compare
            && let Some(c) = &mut self.compare
        {
            c.reopen(&self.ctx, d.saved);
        }
    }
}

fn body(ui: &mut Ui, d: &mut FileDiff, t: &Theme, act: &mut Option<Act>) {
    paths_row(ui, d, t, act);
    ui.add_space(6.0);
    toolbar(ui, d, t, act);
    ui.add_space(6.0);
    // The window sizes itself to its content, so ask for a useful height.
    let size = Vec2::new(ui.available_width(), ui.available_height().max(480.0));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // Opaque, so the file list behind a glass window doesn't show through the code.
    ui.painter().rect_filled(rect.expand(2.0), 6, t.surface);
    let error = match &d.content {
        Content::Error(e) => Some(e.clone()),
        _ => None,
    };
    if let Some(e) = error {
        message(ui, rect, t, "Can't compare", &e);
    } else if matches!(d.content, Content::Empty) {
        message(
            ui,
            rect,
            t,
            "Pick two files",
            "Type or paste two file paths, then press Compare.",
        );
    } else if matches!(d.content, Content::Loading(_)) {
        ui.put(
            Rect::from_center_size(rect.center(), Vec2::splat(28.0)),
            egui::Spinner::new(),
        );
    } else if matches!(d.content, Content::Text(_)) {
        text_body(ui, rect, d, t, act);
    } else {
        hex_body(ui, rect, d, t);
    }
}

fn message(ui: &Ui, rect: Rect, t: &Theme, title: &str, sub: &str) {
    let p = ui.painter();
    p.text(
        rect.center() - Vec2::new(0.0, 12.0),
        egui::Align2::CENTER_CENTER,
        title,
        FontId::proportional(t.label() + 3.0),
        t.text,
    );
    p.text(
        rect.center() + Vec2::new(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        sub,
        FontId::proportional(t.font),
        t.muted,
    );
}

fn paths_row(ui: &mut Ui, d: &mut FileDiff, t: &Theme, act: &mut Option<Act>) {
    ui.horizontal(|ui| {
        // Swap button, Compare button, the fields' inner margins and the gaps between the four
        // widgets; asking for more than is left would make the window grow every frame.
        let fixed = 32.0 + 110.0 + 2.0 * 16.0 + 3.0 * ui.spacing().item_spacing.x;
        let w = ((ui.available_width() - fixed) / 2.0).max(120.0);
        let field = |ui: &mut Ui, s: &mut String, hint: &str| {
            ui.add(
                egui::TextEdit::singleline(s)
                    .hint_text(hint)
                    .desired_width(w)
                    .margin(egui::Margin::symmetric(8, 6)),
            )
        };
        let a = field(ui, &mut d.paths[0], "Left file");
        if theme::icon_button(ui, glyph::SWAP, true)
            .on_hover_text("Swap sides")
            .clicked()
        {
            *act = Some(Act::Swap);
        }
        let b = field(ui, &mut d.paths[1], "Right file");
        let enter = (a.lost_focus() || b.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
        if ghost_button(ui, t, Some(glyph::COMPARE), "Compare", false)
            .on_hover_text("Compare again (reloads both files)")
            .clicked()
            || enter
        {
            *act = Some(Act::Reload);
        }
    });
}

fn toolbar(ui: &mut Ui, d: &mut FileDiff, t: &Theme, act: &mut Option<Act>) {
    ui.horizontal(|ui| {
        let n = d.count();
        let prev = ui.add_enabled_ui(n > 0, |ui| {
            theme::icon_button(ui, glyph::UP, n > 0).on_hover_text("Previous difference (F7 or Alt+Up)")
        });
        if prev.inner.clicked() {
            *act = Some(Act::Prev);
        }
        let next = ui.add_enabled_ui(n > 0, |ui| {
            theme::icon_button(ui, glyph::DOWN, n > 0).on_hover_text("Next difference (F8 or Alt+Down)")
        });
        if next.inner.clicked() {
            *act = Some(Act::Next);
        }
        let label = match (&d.content, d.current) {
            (Content::Text(_) | Content::Binary(_), _) if n == 0 => "Identical".to_owned(),
            (Content::Text(_), Some(c)) => format!("Difference {} of {n}", c + 1),
            (Content::Binary(_), Some(c)) => format!("Row {} of {n} with differences", c + 1),
            (Content::Text(_) | Content::Binary(_), None) => format!("{n} differences"),
            _ => String::new(),
        };
        ui.label(RichText::new(label).color(t.text));
        ui.add_space(10.0);
        if matches!(d.content, Content::Text(_)) {
            let before = (d.opts, d.only_diffs);
            ui.checkbox(&mut d.opts.ignore_whitespace, "Ignore whitespace")
                .on_hover_text("Indentation, trailing spaces and runs of spaces don't count");
            ui.checkbox(&mut d.opts.ignore_case, "Ignore case");
            ui.checkbox(&mut d.only_diffs, "Only differences")
                .on_hover_text("Hide unchanged lines, keeping a few around each change");
            if before != (d.opts, d.only_diffs) {
                *act = Some(Act::Rediff);
            }
            ui.add_space(6.0);
            let can_undo = !d.undo.is_empty();
            if ui
                .add_enabled_ui(can_undo, |ui| {
                    theme::icon_button(ui, glyph::UNDO, can_undo).on_hover_text("Undo (Ctrl+Z)")
                })
                .inner
                .clicked()
            {
                *act = Some(Act::Undo);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match &d.content {
                Content::Text(v) => {
                    let (lo, ro, ch) = v.diff.counts();
                    for (n, label, c) in [
                        (ro, "added", green(t)),
                        (lo, "removed", red(t)),
                        (ch, "changed", amber(t)),
                    ] {
                        if n > 0 {
                            pill(ui, &format!("{n} {label}"), c, t);
                        }
                    }
                    if v.diff.approximate {
                        ui.label(RichText::new("large change, alignment approximate").color(t.warn))
                            .on_hover_text("Comparing took too long, so the result may not be the smallest set of changes.");
                    }
                }
                Content::Binary(b) => {
                    if let Some(f) = b.first {
                        ui.label(
                            RichText::new(format!(
                                "{} bytes differ · first at 0x{f:X} ({f})",
                                b.differing
                            ))
                            .color(amber(t)),
                        );
                    }
                }
                _ => {}
            }
            if let Some(s) = &d.status {
                ui.label(RichText::new(s).color(t.muted));
            }
        });
    });
}

fn pill(ui: &mut Ui, label: &str, c: Color32, t: &Theme) {
    let font = FontId::proportional(t.font - 2.5);
    let g = theme::galley(ui, label, font, c, f32::INFINITY);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 14.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, t.round(5.0, 20.0), c.gamma_multiply(0.16));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, c);
}

fn mono(t: &Theme) -> FontId {
    FontId::monospace(t.font - 0.5)
}

fn char_width(ui: &Ui, font: &FontId) -> f32 {
    theme::galley(
        ui,
        "MMMMMMMMMM",
        font.clone(),
        Color32::WHITE,
        f32::INFINITY,
    )
    .size()
    .x / 10.0
}

/// Header strip for one side: name, encoding, line endings, size, date and a Save button.
fn side_header(ui: &mut Ui, rect: Rect, f: &File, side: usize, t: &Theme, act: &mut Option<Act>) {
    let p = ui.painter_at(rect);
    let mut info = vec![
        f.text.encoding.label().to_owned(),
        if f.text.mixed_eol {
            format!("{} (mixed)", f.text.eol.label())
        } else {
            f.text.eol.label().to_owned()
        },
        format!("{} lines", f.text.lines.len()),
        format_size(f.size),
    ];
    if let Some(m) = f.modified {
        info.push(format_time(m));
    }
    if f.text.lossy {
        info.push("read-only (unsupported characters)".into());
    }
    let title = format!("{}{}", name(&f.path), if f.dirty { " •" } else { "" });
    p.text(
        Pos2::new(rect.left() + 8.0, rect.top() + 2.0),
        egui::Align2::LEFT_TOP,
        title,
        FontId::proportional(t.font),
        if f.dirty { t.accent } else { t.text },
    );
    p.text(
        Pos2::new(rect.left() + 8.0, rect.bottom() - 3.0),
        egui::Align2::LEFT_BOTTOM,
        info.join(" · "),
        FontId::proportional(t.font - 2.5),
        t.muted,
    );
    ui.interact(rect, Id::unique(("diff-head", side)), Sense::hover())
        .on_hover_text(f.path.display().to_string());
    if f.dirty {
        let r = Rect::from_min_size(
            Pos2::new(rect.right() - 74.0, rect.center().y - 14.0),
            Vec2::new(66.0, 28.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(r));
        if child
            .button("Save")
            .on_hover_text("Save this side (Ctrl+S saves both)")
            .clicked()
        {
            *act = Some(Act::Save(side));
        }
    }
}

/// Text in `text` coloured by syntax `spans`, with `marks` (changed words) on a background.
fn line_job(
    text: &str,
    spans: &[Span],
    marks: &[std::ops::Range<usize>],
    font: &FontId,
    plain: Color32,
    mark_bg: Color32,
) -> LayoutJob {
    let mut cuts = vec![0, text.len()];
    for r in spans.iter().map(|s| &s.range).chain(marks) {
        cuts.push(r.start.min(text.len()));
        cuts.push(r.end.min(text.len()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut job = LayoutJob::default();
    for w in cuts.windows(2) {
        let Some(piece) = text.get(w[0]..w[1]) else {
            continue;
        };
        let at = |r: &std::ops::Range<usize>| r.start <= w[0] && w[0] < r.end;
        let span = spans.iter().find(|s| at(&s.range));
        job.append(
            &piece.replace('\t', "    "),
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: span.map_or(plain, |s| s.color),
                italics: span.is_some_and(|s| s.italic),
                background: if marks.iter().any(at) {
                    mark_bg
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            },
        );
    }
    job
}

fn text_body(ui: &mut Ui, rect: Rect, d: &mut FileDiff, t: &Theme, act: &mut Option<Act>) {
    let Content::Text(v) = &d.content else {
        return;
    };
    let font = mono(t);
    let cw = char_width(ui, &font);
    let row_h = (t.font + 7.0).round();
    let digits = v
        .files
        .iter()
        .map(|f| f.text.lines.len())
        .max()
        .unwrap_or(1)
        .to_string()
        .len()
        .max(3);
    let num_w = digits as f32 * cw + 14.0;
    let mid = 40.0;
    let head_h = 40.0;
    let area = Rect::from_min_max(
        rect.min,
        Pos2::new(rect.right() - OVERVIEW_W - 4.0, rect.bottom()),
    );
    let col_w = ((area.width() - mid) / 2.0).max(60.0);
    let text_w = col_w - num_w;
    // Header.
    for (k, f) in v.files.iter().enumerate() {
        let x = area.left() + k as f32 * (col_w + mid);
        let r = Rect::from_min_size(Pos2::new(x, area.top()), Vec2::new(col_w, head_h));
        side_header(ui, r, f, k, t, act);
    }
    ui.painter().hline(
        area.x_range(),
        area.top() + head_h,
        Stroke::new(1.0, t.line),
    );
    let body = Rect::from_min_max(Pos2::new(area.left(), area.top() + head_h + 1.0), area.max);
    if v.diff.hunks.is_empty() {
        let msg = if d.opts == Options::default() {
            "The files are identical"
        } else {
            "No differences (with the ignore options on)"
        };
        ui.painter().text(
            Pos2::new(body.center().x, body.top() + 14.0),
            egui::Align2::CENTER_CENTER,
            msg,
            FontId::proportional(t.font),
            green(t),
        );
    }
    // Sideways scrolling: Shift+wheel or a sideways swipe over the text.
    let max_h = (v.widest as f32 * cw + 24.0 - text_w).max(0.0);
    if ui.rect_contains_pointer(body) {
        let dx = ui.input(|i| i.smooth_scroll_delta.x);
        d.hscroll = (d.hscroll - dx).clamp(0.0, max_h);
    }
    d.hscroll = d.hscroll.min(max_h);
    let hscroll = d.hscroll;
    let current = d
        .current
        .and_then(|c| v.diff.hunks.get(c))
        .map(|h| h.rows.clone());
    let (red, green_c, amber_c) = (red(t), green(t), amber(t));
    let bg_removed = red.gamma_multiply(0.16);
    let bg_added = green_c.gamma_multiply(0.16);
    let bg_changed = amber_c.gamma_multiply(0.14);
    let mark = amber_c.gamma_multiply(if t.dark { 0.42 } else { 0.38 });
    let filler = t.faint.gamma_multiply(0.07);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("file-diff-body")
        .auto_shrink([false, false]);
    if let Some(j) = d.jump.take() {
        scroll = scroll.vertical_scroll_offset((j.saturating_sub(4)) as f32 * row_h);
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 0.0;
    let out = scroll.show_rows(&mut child, row_h, v.disp.len(), |ui, range| {
        for di in range {
            // Text rows only sense hover, so the copy arrows on top of them get the clicks.
            let sense = if matches!(v.disp[di], Disp::Gap(..)) {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (r, resp) = ui.allocate_exact_size(Vec2::new(body.width(), row_h), sense);
            match v.disp[di] {
                Disp::Gap(start, n) => {
                    ui.painter().rect_filled(
                        r.shrink2(Vec2::new(0.0, 2.0)),
                        4,
                        if resp.hovered() { t.hover } else { filler },
                    );
                    ui.painter().text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("⋯ {n} unchanged lines · click to show"),
                        FontId::proportional(t.font - 2.0),
                        t.muted,
                    );
                    if resp.clicked() {
                        *act = Some(Act::Expand(start));
                    }
                }
                Disp::Row(i) => {
                    let row = &v.diff.rows[i];
                    let p = ui.painter();
                    let side_rect = |k: usize| {
                        let x = r.left() + k as f32 * (col_w + mid);
                        Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(col_w, row_h))
                    };
                    for k in 0..2 {
                        let line = if k == 0 { row.left } else { row.right };
                        let sr = side_rect(k);
                        let bg = match (row.kind, line) {
                            (Kind::Same, _) => Color32::TRANSPARENT,
                            (_, None) => filler,
                            (Kind::Changed, _) => bg_changed,
                            (Kind::LeftOnly, _) => bg_removed,
                            (Kind::RightOnly, _) => bg_added,
                        };
                        p.rect_filled(sr, 0, bg);
                        let Some(n) = line else { continue };
                        let f = &v.files[k];
                        p.text(
                            Pos2::new(sr.left() + num_w - 8.0, sr.center().y),
                            egui::Align2::RIGHT_CENTER,
                            (n + 1).to_string(),
                            FontId::monospace(t.font - 2.0),
                            t.faint,
                        );
                        let tr =
                            Rect::from_x_y_ranges(sr.left() + num_w..=sr.right(), sr.y_range());
                        let job = line_job(
                            &f.text.lines[n],
                            f.spans.get(n).map_or(&[][..], Vec::as_slice),
                            &row.inline[k],
                            &font,
                            t.text,
                            mark,
                        );
                        let g = ui.painter().layout_job(job);
                        p.with_clip_rect(tr.intersect(body)).galley(
                            Pos2::new(tr.left() + 4.0 - hscroll, tr.center().y - g.size().y / 2.0),
                            g,
                            t.text,
                        );
                    }
                    // Middle gutter: current-block bar and copy arrows on a block's first row.
                    let gx = r.left() + col_w;
                    let gutter = Rect::from_x_y_ranges(gx..=gx + mid, r.y_range());
                    if row.kind != Kind::Same {
                        p.rect_filled(gutter, 0, filler);
                    }
                    if current.as_ref().is_some_and(|c| c.contains(&i)) {
                        p.rect_filled(
                            Rect::from_center_size(gutter.center(), Vec2::new(3.0, row_h)),
                            0,
                            t.accent,
                        );
                    }
                    if let Ok(h) = v.diff.hunks.binary_search_by_key(&i, |h| h.rows.start) {
                        for (k, g, tip) in [
                            (0, glyph::CHEVRON_RIGHT, "Copy this block to the right"),
                            (1, glyph::CHEVRON_LEFT, "Copy this block to the left"),
                        ] {
                            let target = 1 - k;
                            if v.files[target].text.lossy {
                                continue;
                            }
                            let c = Pos2::new(
                                gutter.left() + 10.0 + k as f32 * 20.0,
                                gutter.center().y,
                            );
                            let br = Rect::from_center_size(c, Vec2::splat(18.0));
                            let b =
                                ui.interact(br, Id::unique(("diff-copy", h, k)), Sense::click());
                            if b.hovered() {
                                ui.painter().rect_filled(br, 4, t.hover);
                            }
                            theme::paint_glyph(
                                ui,
                                c,
                                g,
                                9.0,
                                if b.hovered() { t.accent } else { t.muted },
                            );
                            if b.on_hover_text(tip).clicked() {
                                *act = Some(Act::Copy(h, k == 0));
                            }
                        }
                    }
                    if resp.hovered()
                        && act.is_none()
                        && ui.input(|i| i.pointer.primary_clicked())
                        && let Some(h) = v.diff.hunks.iter().position(|h| h.rows.contains(&i))
                    {
                        d.current = Some(h);
                    }
                }
            }
        }
    });
    // Overview: where the changes are in the whole file, and the visible part.
    let ov = Rect::from_x_y_ranges(rect.right() - OVERVIEW_W..=rect.right(), body.y_range());
    ui.painter().rect_filled(ov, 3, filler);
    let total = v.disp.len().max(1) as f32;
    let y = |di: usize| ov.top() + di as f32 / total * ov.height();
    for h in &v.diff.hunks {
        let kinds = &v.diff.rows[h.rows.clone()];
        let c = if kinds.iter().all(|r| r.kind == Kind::LeftOnly) {
            red
        } else if kinds.iter().all(|r| r.kind == Kind::RightOnly) {
            green_c
        } else {
            amber_c
        };
        let y0 = y(v.disp_of_row[h.rows.start]);
        let y1 = y(v.disp_of_row[h.rows.end - 1] + 1).max(y0 + 2.0);
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(ov.left() + 2.0..=ov.right() - 2.0, y0..=y1),
            1,
            c,
        );
    }
    let content_h = out.content_size.y.max(1.0);
    let vis0 = ov.top() + out.state.clamped_offset().y / content_h * ov.height();
    let vis1 = vis0 + out.inner_rect.height() / content_h * ov.height();
    ui.painter().rect_stroke(
        Rect::from_x_y_ranges(ov.x_range(), vis0..=vis1.min(ov.bottom())),
        2,
        Stroke::new(1.0, t.muted),
        egui::StrokeKind::Inside,
    );
    let ovr = ui.interact(ov, Id::unique("diff-overview"), Sense::click_and_drag());
    if (ovr.clicked() || ovr.dragged())
        && let Some(pos) = ovr.interact_pointer_pos()
    {
        let di = ((pos.y - ov.top()) / ov.height() * total) as usize;
        *act = Some(Act::JumpTo(di.min(v.disp.len().saturating_sub(1)) + 4));
    }
}

fn hex_body(ui: &mut Ui, rect: Rect, d: &mut FileDiff, t: &Theme) {
    let Content::Binary(b) = &d.content else {
        return;
    };
    let font = mono(t);
    let cw = char_width(ui, &font);
    let row_h = (t.font + 7.0).round();
    let head_h = 40.0;
    let off_w = 10.0 * cw;
    let side_w = (HEX_ROW * 3 + 1 + HEX_ROW) as f32 * cw + 16.0;
    let mid = 16.0;
    for k in 0..2 {
        let x = rect.left() + off_w + k as f32 * (side_w + mid);
        let (size, modified) = b.meta[k];
        let path = PathBuf::from(d.paths[k].trim());
        let p = ui.painter();
        p.text(
            Pos2::new(x, rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            name(&path),
            FontId::proportional(t.font),
            t.text,
        );
        let mut info = format!("binary · {}", format_size(size));
        if let Some(m) = modified {
            info.push_str(&format!(" · {}", format_time(m)));
        }
        p.text(
            Pos2::new(x, rect.top() + head_h - 3.0),
            egui::Align2::LEFT_BOTTOM,
            info,
            FontId::proportional(t.font - 2.5),
            t.muted,
        );
    }
    ui.painter().hline(
        rect.x_range(),
        rect.top() + head_h,
        Stroke::new(1.0, t.line),
    );
    let body = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + head_h + 1.0), rect.max);
    let mark = amber(t).gamma_multiply(0.42);
    let missing = t.faint.gamma_multiply(0.07);
    let current = d.current.and_then(|c| b.diff_rows.get(c)).copied();
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("file-diff-hex")
        .auto_shrink([false, false]);
    if let Some(j) = d.jump.take() {
        scroll = scroll.vertical_scroll_offset(j.saturating_sub(4) as f32 * row_h);
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 0.0;
    scroll.show_rows(&mut child, row_h, b.rows(), |ui, range| {
        for row in range {
            let (r, _) = ui.allocate_exact_size(Vec2::new(body.width(), row_h), Sense::hover());
            let base = row * HEX_ROW;
            let differs = b.diff_rows.binary_search(&row).is_ok();
            let p = ui.painter();
            if current == Some(row) {
                p.rect_filled(
                    Rect::from_min_size(r.min, Vec2::new(3.0, row_h)),
                    0,
                    t.accent,
                );
            }
            p.text(
                Pos2::new(r.left() + 6.0, r.center().y),
                egui::Align2::LEFT_CENTER,
                format!("{base:08X}"),
                font.clone(),
                if differs { t.text } else { t.faint },
            );
            for k in 0..2 {
                let data = &b.data[k];
                let other = &b.data[1 - k];
                let x = r.left() + off_w + k as f32 * (side_w + mid);
                let mut job = LayoutJob::default();
                let fmt = |bg| TextFormat {
                    font_id: font.clone(),
                    color: t.text,
                    background: bg,
                    ..Default::default()
                };
                let mut ascii = LayoutJob::default();
                for i in base..base + HEX_ROW {
                    let (hex, ch, bg) = match data.get(i) {
                        Some(&v) => {
                            let bg = if other.get(i) != Some(&v) {
                                mark
                            } else {
                                Color32::TRANSPARENT
                            };
                            let ch = if v.is_ascii_graphic() || v == b' ' {
                                v as char
                            } else {
                                '·'
                            };
                            (format!("{v:02X}"), ch, bg)
                        }
                        None => ("  ".into(), ' ', missing),
                    };
                    job.append(&hex, 0.0, fmt(bg));
                    job.append(
                        if i % HEX_ROW == 7 { "  " } else { " " },
                        0.0,
                        fmt(Color32::TRANSPARENT),
                    );
                    ascii.append(&ch.to_string(), 0.0, fmt(bg));
                }
                let g = p.layout_job(job);
                let gw = g.size().x;
                p.galley(Pos2::new(x, r.center().y - g.size().y / 2.0), g, t.text);
                let g = p.layout_job(ascii);
                p.galley(
                    Pos2::new(x + gw + cw, r.center().y - g.size().y / 2.0),
                    g,
                    t.text,
                );
            }
        }
    });
}
