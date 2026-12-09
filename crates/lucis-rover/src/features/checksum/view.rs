//! "Checksums" window: digests of the selected files computed in the background, copied,
//! compared with a pasted digest or with each other, saved as a checksum list, or checked
//! against a list (`*.sha256`, `SHA256SUMS`, `*.md5`, `*.b3`, `*.sfv`, …).

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use egui::{Align, FontId, Id, Key, Layout, Modifiers, RichText, Ui};
use lucis_rover_core::format::format_size;

use crate::app::App;
use crate::checksum::{self, Algo};
use crate::theme::{self, Theme, glyph};
use crate::ui::repaint::wake;
use crate::ui::theme::status::{green, red};
use crate::ui::widgets::{ghost_button, label_badge as badge, primary_button};

pub(crate) use super::state::Checksums;
use super::state::*;

enum Act {
    Toggle(Algo),
    Cancel,
    Save(Algo),
    CopyAll,
    Close,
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
            on[a.index()] = self
                .preferences
                .settings
                .checksum_algos
                .iter()
                .any(|n| n == a.name());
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
                    self.features.checksums = Some(Checksums::new(
                        rows,
                        [false; 6],
                        Some(list.clone()),
                        &wake(&self.ctx),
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
        self.features.checksums = Some(Checksums::new(rows, on, None, &wake(&self.ctx)));
    }

    pub(crate) fn checksums_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(c) = &mut self.features.checksums else {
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
                    self.preferences.settings.checksum_algos =
                        c.algos().iter().map(|a| a.name().to_owned()).collect();
                }
                c.start(&wake(ctx));
            }
            Act::Cancel => c.cancel(),
            Act::Save(a) => c.save(a),
            Act::CopyAll => {
                ctx.copy_text(c.all_text());
                c.status = Some("Copied".to_owned());
            }
            Act::Close => self.features.checksums = None,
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
            .load(Ordering::Relaxed)
            .checked_sub(1)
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
