//! "Checksums" window: digests of the selected files computed in the background, copied,
//! compared with a pasted digest or with each other, saved as a checksum list, or checked
//! against a list (`*.sha256`, `SHA256SUMS`, `*.md5`, `*.b3`, `*.sfv`, …).

use std::sync::atomic::Ordering;

use egui::{Align, FontId, Id, Key, Layout, Modifiers, RichText, Ui};
use lucis_rover_core::format::format_size;

use crate::checksum::Algo;
use crate::theme::{self, Theme, glyph};
use crate::ui::theme::status::{green, red};
use crate::ui::widgets::{ghost_button, label_badge as badge, primary_button};

pub(crate) use super::state::Checksums;
use super::state::*;

pub(super) enum Act {
    Toggle(Algo),
    Cancel,
    Save(Algo),
    CopyAll,
    Close,
}

pub(super) fn show(ctx: &egui::Context, c: &mut Checksums) -> Option<Act> {
    let t = Theme::get(ctx);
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

    act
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
            let label = format!("{name} · {} of {}", format_size(done), format_size(j.total));
            ui.allocate_ui(egui::vec2(ui.available_width() - 90.0, 0.0), |ui| {
                crate::ui::widgets::progress_row(ui, &label, Some(frac.min(1.0)), "")
            });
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
                                    crate::ui::widgets::message_bar(
                                        ui,
                                        crate::ui::widgets::Severity::Error,
                                        e,
                                    );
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
