//! "Find duplicate files": scans the current folder (or the selected folders) in the
//! background, lists groups of identical files and sends the ticked copies to the Recycle Bin.
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use egui::{Id, RichText, Sense, Ui};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::dups::Group;

use crate::theme::{Theme, glyph};
use crate::ui::repaint::wake;
use crate::ui::widgets::{ghost_button, primary_button};

pub(crate) use super::state::DupFinder;
use super::state::*;

enum Row {
    Header(usize),
    File(usize, usize),
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) close: bool,
    pub(super) trash: Option<Vec<PathBuf>>,
    pub(super) reveal: Option<PathBuf>,
}

pub(super) fn show(
    ctx: &egui::Context,
    d: &mut DupFinder,
    show_recycle_bin_controls: bool,
) -> Outcome {
    let t = Theme::get(ctx);
    d.poll();
    if d.scan.is_some() {
        ctx.request_repaint_after(Duration::from_millis(120));
    }
    let mut close = false;
    let mut trash: Option<Vec<PathBuf>> = None;
    let mut reveal: Option<PathBuf> = None;
    let r = crate::ui::widgets::modal(ctx, Id::unique("find-duplicates")).show(ctx, |ui| {
        ui.set_width(820.0);
        ui.heading("Find duplicate files");
        let roots = d
            .roots
            .iter()
            .map(|r| r.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        ui.label(RichText::new(format!("In {roots} and its subfolders")).color(t.muted));
        ui.add_space(crate::theme::space::L);
        options_row(ui, d, &t);
        ui.add_space(crate::theme::space::L);
        if let Some(error) = &d.error {
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
        } else if let Some(scan) = &d.scan {
            scanning(ui, scan, &t);
        } else if d.groups.is_empty() {
            let (files, took) = d.done.unwrap_or_default();
            empty(ui, &t, files, took, d.freed);
        } else {
            results(ui, d, &t, &mut reveal);
        }
        ui.add_space(crate::theme::space::L);
        footer(ui, d, &t, show_recycle_bin_controls, &mut close, &mut trash);
    });

    Outcome {
        close: close || r.should_close(),
        trash,
        reveal,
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
            d.start(&wake(ui.ctx()));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if d.scan.is_some() {
                if ghost_button(ui, t, Some(crate::theme::glyph::STOP), "Stop", false).clicked() {
                    d.stop();
                }
            } else if ghost_button(ui, t, Some(glyph::REFRESH), "Scan again", false).clicked() {
                d.start(&wake(ui.ctx()));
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
            ui.allocate_ui(egui::vec2(420.0, 0.0), |ui| {
                crate::ui::widgets::progress_row(ui, &label, frac, "")
            });
        });
    });
}

fn empty(ui: &mut Ui, t: &Theme, files: u64, took: Duration, freed: u64) {
    card(ui, t, 140.0, |ui| {
        ui.add_space(40.0);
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
        crate::ui::widgets::empty_state(ui, t, &title, &sub);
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
                    let g = if matches!(rule, Keep::None) {
                        crate::theme::glyph::CLEAR
                    } else {
                        crate::theme::glyph::CHECK
                    };
                    if ui.add(crate::ui::widgets::icon_text(g, label)).clicked() {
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
    show_recycle_bin_controls: bool,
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
            if ghost_button(ui, t, Some(crate::theme::glyph::CLOSE), "Close", false).clicked() {
                *close = true;
            }
            ui.add_space(6.0);
            let ok = !marked.is_empty() && all == 0;
            if show_recycle_bin_controls {
                let r = ui.add_enabled_ui(ok, |ui| {
                    primary_button(ui, t, glyph::DELETE, "Move to Recycle Bin")
                });
                if ok && r.inner.clicked() {
                    *trash = Some(marked);
                }
            }
        });
    });
}

fn card(ui: &mut Ui, t: &Theme, min_h: f32, add: impl FnOnce(&mut Ui)) {
    crate::ui::widgets::card(ui, t, min_h, egui::Margin::symmetric(12, 8), add);
}
