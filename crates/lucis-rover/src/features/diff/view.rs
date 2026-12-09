//! "Compare files": two files side by side, Beyond Compare style. Lines are aligned, changed
//! blocks are coloured with the changed words highlighted, syntax colours are kept, and each
//! block can be copied to the other side and saved (encoding and line endings preserved).
//! Binary files get an aligned hex view with the differing bytes marked.

use std::path::PathBuf;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, FontId, Id, Key, Layout, Modal, Modifiers, Pos2, Rect, RichText, Sense, Stroke,
    Ui, UiBuilder, Vec2,
};
use lucis_rover_core::format::{format_size, format_time};
use lucis_rover_ops::textdiff::{Kind, Options};

use crate::app::App;
use crate::services::highlight::Span;
use crate::theme::{self, Theme, glyph};
use crate::ui::repaint::wake;
use crate::ui::theme::status::{amber, green, red};
use crate::ui::widgets::{ghost_button, pill, primary_button};

pub(crate) use super::state::FileDiff;
use super::state::*;

const OVERVIEW_W: f32 = 12.0;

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

impl App {
    /// "Compare files": two selected files, one selected in each pane, a file and its namesake in
    /// the other pane, or the file picked earlier with "Compare files" and the selected one.
    pub(crate) fn compare_files(&mut self, s: usize) {
        if self.file_diff_saving() {
            self.notify("A file comparison is saving. Wait before opening another comparison.");
            return;
        }
        let files = |side: usize| -> Vec<PathBuf> {
            self.pane(side)
                .selected_entries()
                .filter(|e| !e.is_dir)
                .map(|e| e.path.clone())
                .collect()
        };
        let mine = files(s);
        let other = if self.navigation.split {
            files(1 - s)
        } else {
            Vec::new()
        };
        let ordered = |a: PathBuf, b: PathBuf| if s == 0 { (a, b) } else { (b, a) };
        let pair = match (mine.as_slice(), other.as_slice()) {
            ([a, b], _) => Some((a.clone(), b.clone())),
            ([a], [b]) => Some(ordered(a.clone(), b.clone())),
            ([a], _) => {
                let twin = self
                    .navigation
                    .split
                    .then(|| self.current(1 - s))
                    .flatten()
                    .and_then(|d| a.file_name().map(|n| d.join(n)))
                    .filter(|p| p.is_file() && p != a);
                if let Some(p) = self
                    .presentation
                    .diff_pick
                    .take()
                    .filter(|p| p != a && p.is_file())
                {
                    Some((p, a.clone()))
                } else if let Some(twin) = twin {
                    Some(ordered(a.clone(), twin))
                } else {
                    self.notify(format!(
                        "Picked \"{}\". Now right-click the second file and choose Compare with.",
                        name(a)
                    ));
                    self.presentation.diff_pick = Some(a.clone());
                    return;
                }
            }
            _ => None,
        };
        let (a, b) = pair.unzip();
        self.presentation.diff_pick = None;
        self.features.file_diff = Some(FileDiff::new(
            a,
            b,
            &wake(&self.ctx),
            Theme::get(&self.ctx).dark,
        ));
    }

    pub(crate) fn compare_files_for(&mut self, a: PathBuf, b: PathBuf, from_compare: bool) {
        if self.file_diff_saving() {
            self.notify("A file comparison is saving. Wait before opening another comparison.");
            return;
        }
        let mut d = FileDiff::new(
            Some(a),
            Some(b),
            &wake(&self.ctx),
            Theme::get(&self.ctx).dark,
        );
        d.back_to_compare = from_compare;
        self.features.file_diff = Some(d);
    }

    pub(crate) fn file_diff_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let quit_modal = self.features.ops.confirm_quit;
        let mutations_busy = self.features.props.is_editing()
            || self.features.storage.changing_storage()
            || self.features.network.connections_running()
            || self.features.plugins.actions_running()
            || self.services.components.installing()
            || self.features.cloud.configuration_running();
        let Some(d) = &mut self.features.file_diff else {
            return;
        };
        d.poll();
        if let Some(pending) = d.take_after_save() {
            match pending {
                Pending::Close => return self.close_file_diff(),
                Pending::Reload => d.load(&wake(ctx), t.dark),
            }
        }
        let mut act = None;
        if d.confirm.is_none() && !quit_modal && !ctx.egui_wants_keyboard_input() {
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
        if let Some(p) = d.confirm
            && !quit_modal
        {
            let r = Modal::new(Id::unique("file-diff-confirm")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Save changes?");
                ui.add_space(6.0);
                ui.label("The files have changes that haven't been saved.");
                if mutations_busy {
                    ui.label("Wait for Properties and storage changes to finish before saving.");
                }
                ui.add_space(12.0);
                let mut choice = None;
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled_ui(!mutations_busy, |ui| {
                            primary_button(ui, &t, glyph::CHECK, "Save")
                        })
                        .inner
                        .clicked()
                    {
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
                    d.save_all(&wake(ctx));
                }
                d.confirm = None;
                if d.saving() {
                    d.after_save = Some(p);
                } else if !d.dirty() || !save {
                    match p {
                        Pending::Close => return self.close_file_diff(),
                        Pending::Reload => {
                            d.load(&wake(ctx), t.dark);
                        }
                    }
                }
            }
        }
        let Some(act) = act else { return };
        if mutations_busy && matches!(act, Act::Save(_) | Act::SaveAll) {
            d.status = Some(
                "Wait for Properties and storage changes to finish before saving this comparison."
                    .into(),
            );
            return;
        }
        if d.saving() {
            match act {
                Act::Close => {
                    d.after_save = Some(Pending::Close);
                    d.status.get_or_insert_with(|| {
                        "Saving file changes; this window will close after successful saves.".into()
                    });
                    return;
                }
                Act::Reload => {
                    d.after_save = Some(Pending::Reload);
                    return;
                }
                Act::Copy(..) | Act::Undo | Act::Save(_) | Act::SaveAll | Act::Swap => return,
                _ => {}
            }
        }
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
            Act::Save(s) => d.save(s, &wake(ctx)),
            Act::SaveAll => d.save_all(&wake(ctx)),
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
                    d.load(&wake(ctx), t.dark);
                }
            }
            Act::Reload => {
                if d.dirty() {
                    d.confirm = Some(Pending::Reload);
                } else {
                    d.load(&wake(ctx), t.dark);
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

    pub(crate) fn file_diff_saving(&self) -> bool {
        self.features
            .file_diff
            .as_ref()
            .is_some_and(FileDiff::saving)
    }

    pub(crate) fn file_diff_dirty(&self) -> bool {
        self.features
            .file_diff
            .as_ref()
            .is_some_and(FileDiff::dirty)
    }

    pub(crate) fn close_file_diff(&mut self) {
        if self.file_diff_saving() {
            return;
        }
        let Some(d) = self.features.file_diff.take() else {
            return;
        };
        if d.back_to_compare
            && let Some(c) = &mut self.features.compare
        {
            c.reopen(&wake(&self.ctx), d.saved);
        }
    }
}

fn body(ui: &mut Ui, d: &mut FileDiff, t: &Theme, act: &mut Option<Act>) {
    ui.add_enabled_ui(!d.saving(), |ui| paths_row(ui, d, t, act));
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
        let a = field(ui, d.paths[0].text_mut(), "Left file");
        if a.changed() {
            d.paths[0].apply_edit();
        }
        if theme::icon_button(ui, glyph::SWAP, true)
            .on_hover_text("Swap sides")
            .clicked()
        {
            *act = Some(Act::Swap);
        }
        let b = field(ui, d.paths[1].text_mut(), "Right file");
        if b.changed() {
            d.paths[1].apply_edit();
        }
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
            let can_undo = !d.saving() && !d.undo.is_empty();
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
            if d.saving() {
                ui.spinner();
                ui.label("Saving...");
            }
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
fn side_header(
    ui: &mut Ui,
    rect: Rect,
    f: &File,
    side: usize,
    saving: bool,
    t: &Theme,
    act: &mut Option<Act>,
) {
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
            .add_enabled(!saving, egui::Button::new("Save"))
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
                color: span.map_or(plain, |s| {
                    let [r, g, b] = s.color;
                    Color32::from_rgb(r, g, b)
                }),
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
    let saving = d.saving();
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
        side_header(ui, r, f, k, saving, t, act);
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
                            let can_copy = !saving;
                            let b = ui.interact(
                                br,
                                Id::unique(("diff-copy", h, k)),
                                if can_copy {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                },
                            );
                            if can_copy && b.hovered() {
                                ui.painter().rect_filled(br, 4, t.hover);
                            }
                            theme::paint_glyph(
                                ui,
                                c,
                                g,
                                9.0,
                                if can_copy && b.hovered() {
                                    t.accent
                                } else {
                                    t.muted
                                },
                            );
                            if b.on_hover_text(tip).clicked() && can_copy {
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
        let path = d.paths[k].value();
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
