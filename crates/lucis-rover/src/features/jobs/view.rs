//! Drawing for file operations: the transfer panel, the preview / conflict / error / confirm
//! dialogs, the result toast with Undo, the drop overlay, and the inline rename field.

use eframe::egui::{
    self, Align, Align2, Area, Button, Color32, Id, Key, Layout, Modal, RichText, TextEdit, Ui,
    text::{CCursor, CCursorRange},
};
use lucis_rover_core::{format::format_size, path::display_path};
use lucis_rover_ops::{
    exec::{ErrorChoice, Policy, Resolution},
    names::split_ext,
    plan::{Kind, display_name},
};

use crate::{
    jobs::{Phase, Rename, TOAST_TIME, What, items},
    ui::{formatting::format_time, widgets::ButtonRole},
};

const MAX_LISTED: usize = 6;

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A running transfer's status: percent, sizes, speed, time left and any pause or question.
pub(crate) fn progress_text(job: &Job, fraction: f32) -> String {
    let p = &job.progress;
    let mut info = format!("{:.0}%", fraction * 100.0);
    if p.bytes_total > 0 {
        info.push_str(&format!(
            " — {} of {}",
            format_size(p.bytes_done),
            format_size(p.bytes_total)
        ));
    }
    if job.speed > 1.0 {
        info.push_str(&format!(", {}/s", format_size(job.speed as u64)));
    }
    if let Some(eta) = job.eta() {
        info.push_str(&format!(", {}", eta_text(eta)));
    }
    if job.control.is_paused() {
        info.push_str(" — paused");
    } else if job.has_question() {
        info.push_str(" — waiting for your answer");
    } else if p.verifying {
        info.push_str(" — verifying");
    }
    info
}

fn eta_text(secs: f64) -> String {
    let s = secs.round() as u64;
    match s {
        0..=59 => format!("{s} s left"),
        60..=3599 => format!("{} min left", s.div_ceil(60)),
        _ => format!("{} h {} min left", s / 3600, (s % 3600) / 60),
    }
}

use super::state::{ConfirmDelete, DeletePrompt, Job, Ops, Toast};

pub(super) fn program_banner(
    ui: &mut Ui,
    programs: &crate::services::lock_holders::Programs,
) -> bool {
    let mut reopen = false;
    if programs.is_busy() || programs.error().is_some() || programs.report().is_some() {
        ui.horizontal(|ui| {
            ui.label(if programs.is_closing() {
                "Windows program-close request is still running"
            } else if programs.is_reading() {
                "Windows program review is still running"
            } else {
                "Windows program request has a retained outcome"
            });
            if ui
                .add_enabled(
                    !programs.is_reading(),
                    crate::ui::widgets::icon_text(crate::theme::glyph::DOCUMENT, "Show request")
                        .small(),
                )
                .clicked()
            {
                reopen = true;
            }
        });
    }

    reopen
}

pub(super) fn history_notice(ui: &mut Ui, reason: Option<&str>) {
    if let Some(reason) = reason {
        ui.label(RichText::new(reason).color(ui.visuals().warn_fg_color));
    }
}

pub(super) fn queue_header(ui: &mut Ui, ops: &Ops, queued: usize) -> Option<bool> {
    let mut change = None;

    if queued > 0 || ops.held {
        ui.horizontal(|ui| {
            let held = ops.held;
            let text = match (queued, held) {
                (0, _) => "Queue on hold".to_owned(),
                (n, true) => format!(
                    "{} waiting — queue on hold",
                    count(n as u64, "transfer", "transfers")
                ),
                (n, false) => format!("{} waiting", count(n as u64, "transfer", "transfers")),
            };
            ui.label(RichText::new(text).weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (g, label, tip) = if held {
                    (
                        crate::theme::glyph::PLAY,
                        "Run queue",
                        "Let waiting transfers start",
                    )
                } else {
                    (
                        crate::theme::glyph::PAUSE,
                        "Hold queue",
                        "Keep waiting transfers from starting; running ones go on",
                    )
                };
                if ui
                    .add(crate::ui::widgets::icon_text(g, label).small())
                    .on_hover_text(tip)
                    .clicked()
                {
                    change = Some(!held);
                }
            });
        });
    }

    change
}

pub(super) struct PanelOutcome {
    pub(super) cancel: Option<u64>,
    pub(super) force: Option<u64>,
    pub(super) reorder: Option<(u64, bool)>,
}

pub(super) fn job_rows(ui: &mut Ui, ops: &Ops, queued: usize) -> PanelOutcome {
    let mut cancel = None;
    let mut force = None;
    let mut reorder = None;

    let mut position = 0;
    for job in ops.active() {
        let nth = if job.phase == Phase::Queued {
            position += 1;
            position
        } else {
            0
        };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(job.title()).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if crate::theme::icon_button_sized(ui, crate::theme::glyph::CLOSE, true, 24.0, 10.0)
                    .on_hover_text("Cancel")
                    .button_role("Cancel")
                    .clicked()
                {
                    cancel = Some(job.id);
                }
                if job.phase == Phase::Running {
                    let paused = job.control.is_paused();
                    let g = if paused {
                        crate::theme::glyph::PLAY
                    } else {
                        crate::theme::glyph::PAUSE
                    };
                    let tip = if paused { "Resume" } else { "Pause" };
                    if crate::theme::icon_button_sized(ui, g, true, 24.0, 11.0)
                        .on_hover_text(tip)
                        .button_role(tip)
                        .clicked()
                    {
                        job.control.set_paused(!paused);
                    }
                }
                if job.phase == Phase::Queued {
                    if ui
                        .add(
                            crate::ui::widgets::icon_text(crate::theme::glyph::PLAY, "Start now")
                                .small(),
                        )
                        .on_hover_text("Run at the same time as the transfer using this drive")
                        .clicked()
                    {
                        force = Some(job.id);
                    }
                    if queued > 1 {
                        if crate::theme::icon_button_sized(
                            ui,
                            crate::theme::glyph::CHEVRON_DOWN,
                            nth < queued,
                            22.0,
                            10.0,
                        )
                        .on_hover_text("Later in the queue")
                        .button_role("Later in the queue")
                        .clicked()
                        {
                            reorder = Some((job.id, false));
                        }
                        if crate::theme::icon_button_sized(
                            ui,
                            crate::theme::glyph::CHEVRON_UP,
                            nth > 1,
                            22.0,
                            10.0,
                        )
                        .on_hover_text("Earlier in the queue")
                        .button_role("Earlier in the queue")
                        .clicked()
                        {
                            reorder = Some((job.id, true));
                        }
                    }
                }
            });
        });
        match job.phase {
            Phase::Planning => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Preparing… {} items found", job.control.planned()));
                });
            }
            Phase::Queued => {
                let text = if ops.held && !job.forced() {
                    format!("#{nth} in the queue — on hold")
                } else {
                    format!("#{nth} in the queue — waiting for the transfer using this drive")
                };
                ui.label(RichText::new(text).weak());
            }
            Phase::Running | Phase::Review => {
                let p = &job.progress;
                let fraction = if p.bytes_total > 0 {
                    p.bytes_done as f32 / p.bytes_total as f32
                } else if p.steps_total > 0 {
                    p.steps_done as f32 / p.steps_total as f32
                } else {
                    0.0
                };
                let info = progress_text(job, fraction);
                crate::ui::widgets::progress_bar(ui, Some(fraction.clamp(0.0, 1.0)));
                ui.label(RichText::new(info).small().weak());
                if !p.current.as_os_str().is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(display_path(&p.current)).weak().small())
                            .truncate()
                            .show_tooltip_when_elided(false),
                    )
                    .on_hover_text(display_path(&p.current));
                }
            }
        }
    }
    ui.add_space(4.0);

    PanelOutcome {
        cancel,
        force,
        reorder,
    }
}

pub(super) enum SavedAction {
    Resume,
    Discard(Option<usize>),
}

pub(super) fn saved_transfers(ui: &mut Ui, ops: &Ops) -> Option<SavedAction> {
    if ops.saved.is_empty() {
        return None;
    }
    let mut resume = false;
    let mut discard = None;
    let n = ops.saved.len() as u64;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} ready to resume",
                count(n, "transfer", "transfers")
            ))
            .strong(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Discard").small())
                .on_hover_text("Forget them")
                .clicked()
            {
                discard = Some(None);
            }
            if ui
                .add_enabled(
                    !ops.busy(),
                    crate::ui::widgets::icon_text(crate::theme::glyph::PLAY, "Resume").small(),
                )
                .on_hover_text("Plan them again and start; files already copied are skipped")
                .clicked()
            {
                resume = true;
            }
        });
    });
    for (i, t) in ops.saved.iter().enumerate() {
        ui.horizontal(|ui| {
            let mut text = t.title();
            if t.interrupted {
                text.push_str(" (interrupted)");
            }
            ui.add(
                egui::Label::new(RichText::new(text).weak())
                    .truncate()
                    .show_tooltip_when_elided(false),
            )
            .on_hover_text(display_path(&t.dest));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if crate::theme::icon_button_sized(ui, crate::theme::glyph::CLOSE, true, 24.0, 10.0)
                    .on_hover_text("Forget this one")
                    .clicked()
                {
                    discard = Some(Some(i));
                }
            });
        });
    }
    ui.separator();

    if resume {
        Some(SavedAction::Resume)
    } else {
        discard.map(SavedAction::Discard)
    }
}

pub(super) fn delete_dialog(ctx: &egui::Context, c: &ConfirmDelete) -> Option<bool> {
    let mut choice = None;
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    let r = Modal::new(Id::unique("delete-dialog")).show(ctx, |ui| {
        ui.set_max_width(460.0);
        match c.prompt {
            DeletePrompt::Recycle => {
                ui.heading(format!("Move {} to the Recycle Bin?", items(&c.paths)));
                ui.label("You can restore them from the Recycle Bin or with Ctrl+Z.");
            }
            DeletePrompt::Permanent => {
                ui.heading(format!("Permanently delete {}?", items(&c.paths)));
                ui.label("This action can't be undone.");
            }
            DeletePrompt::NoBin => {
                ui.heading(format!(
                    "These items can't be moved to the Recycle Bin. Permanently delete {}?",
                    items(&c.paths)
                ));
                ui.label("This action can't be undone.");
            }
            DeletePrompt::FailedRecycle => {
                ui.heading(format!(
                    "Couldn't recycle every selected item. Permanently delete {}?",
                    items(&c.paths)
                ));
                ui.label(
                    "Only paths with a known, uncompleted recycle outcome are listed. Uncertain items are excluded.",
                );
            }
        }
        list_paths(ui, &c.paths);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let del = if c.prompt == DeletePrompt::Recycle {
                ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Move to Recycle Bin"))
            } else {
                ui.add(
                    Button::new(RichText::new("Delete permanently").color(Color32::WHITE))
                        .fill(Color32::from_rgb(170, 40, 40)),
                )
            };
            if del.clicked() || enter {
                choice = Some(true);
            }
            let cancel_label = if c.prompt == DeletePrompt::FailedRecycle {
                "Keep remaining items"
            } else {
                "Cancel"
            };
            if ui.button(cancel_label).clicked() {
                choice = Some(false);
            }
        });
    });

    choice.or_else(|| r.should_close().then_some(false))
}

pub(super) fn review_dialog(ctx: &egui::Context, job: &mut Job) -> Option<bool> {
    let Some(plan) = &job.plan else { return None };
    let id = job.id;
    let title = job.title();
    let mut choice = None;
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    let r = Modal::new(Id::unique(("review", id))).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.heading(title);
        if plan.is_empty() {
            ui.label("Nothing to do.");
        } else {
            let mut what = Vec::new();
            if plan.files > 0 {
                what.push(count(plan.files, "file", "files"));
            }
            if plan.dirs > 0 {
                what.push(count(plan.dirs, "folder", "folders"));
            }
            ui.label(format!("{}, {}", what.join(", "), format_size(plan.bytes)));
        }
        if let Some(short) = plan.space_short() {
            ui.label(
                RichText::new(format!(
                    "Not enough space: {} more is needed at the destination ({} free).",
                    format_size(short),
                    format_size(plan.free_space.unwrap_or(0))
                ))
                .color(ui.visuals().error_fg_color),
            );
        }
        for p in plan.problems.iter().take(MAX_LISTED) {
            ui.label(RichText::new(format!("⚠ {}", p.message())).color(ui.visuals().warn_fg_color));
        }
        if plan.problems.len() > MAX_LISTED {
            ui.label(format!(
                "…and {} more problems",
                plan.problems.len() - MAX_LISTED
            ));
        }
        if !plan.conflicts.is_empty() {
            ui.add_space(6.0);
            let names: Vec<_> = plan.conflicts.iter().map(|c| c.1.clone()).collect();
            ui.label(format!(
                "{} already {} in \"{}\":",
                items(&names),
                if names.len() == 1 { "exists" } else { "exist" },
                display_name(&plan.dest)
            ));
            list_paths(ui, &names);
            ui.add_space(4.0);
            ui.label("When a name is already taken:");
            let o = &mut job.options;
            ui.radio_value(&mut o.policy, Policy::Ask, "Ask me for each item");
            ui.radio_value(
                &mut o.policy,
                Policy::Overwrite,
                "Replace (replaced files go to the Recycle Bin)",
            );
            ui.radio_value(
                &mut o.policy,
                Policy::ReplaceOlder,
                "Replace only older files",
            );
            ui.radio_value(
                &mut o.policy,
                Policy::KeepBoth,
                "Keep both (number the new ones)",
            );
            ui.radio_value(&mut o.policy, Policy::Skip, "Skip them");
            ui.radio_value(
                &mut o.policy,
                Policy::SkipSame,
                "Skip files already there (same size and date), ask about the rest",
            );
        }
        if !plan.is_empty() && plan.write_bytes > 0 {
            ui.add_space(4.0);
            ui.checkbox(
                &mut job.options.verify,
                "Verify copies afterwards (reads everything back; slower)",
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if plan.is_empty() {
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::CLOSE,
                        "Close",
                    ))
                    .clicked()
                    || enter
                {
                    choice = Some(false);
                }
                return;
            }
            let start = if plan.space_short().is_some() {
                "Start anyway"
            } else {
                "Start"
            };
            if ui.button(start).clicked() || enter {
                choice = Some(true);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::CLOSE,
                    "Cancel",
                ))
                .clicked()
            {
                choice = Some(false);
            }
        });
    });

    choice.or_else(|| r.should_close().then_some(false))
}

#[derive(Default)]
pub(super) struct ConflictOutcome {
    pub(super) cancel: bool,
    pub(super) choice: Option<Resolution>,
}

pub(super) fn conflict_dialog(ctx: &egui::Context, job: &mut Job) -> ConflictOutcome {
    let Some((c, _)) = &job.conflict else {
        return ConflictOutcome::default();
    };
    let mut choice = None;
    let mut cancel = false;
    let mixed = c.src_is_dir || c.dst_is_dir;
    let verb = match &job.what {
        What::Transfer {
            kind: Kind::Move, ..
        } => "moving",
        _ => "copying",
    };
    Modal::new(Id::unique(("conflict", job.id))).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.heading("Replace or skip?");
        ui.label(format!(
            "\"{}\" already exists in \"{}\".",
            display_name(&c.dst),
            c.dst.parent().map(display_name).unwrap_or_default()
        ));
        ui.add_space(4.0);
        egui::Grid::new("conflict-grid")
            .num_columns(3)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                ui.label("");
                ui.label(RichText::new(format!("The one you're {verb}")).strong());
                ui.label(RichText::new("The one already there").strong());
                ui.end_row();
                ui.label("Size");
                ui.label(if c.src_is_dir {
                    "folder".into()
                } else {
                    format_size(c.src_size)
                });
                ui.label(if c.dst_is_dir {
                    "folder".into()
                } else {
                    format_size(c.dst_size)
                });
                ui.end_row();
                ui.label("Modified");
                let newer = match (c.src_modified, c.dst_modified) {
                    (Some(a), Some(b)) if a > b => 1,
                    (Some(a), Some(b)) if b > a => 2,
                    _ => 0,
                };
                let t = |m: Option<std::time::SystemTime>, is_newer: bool| {
                    let s = m.map(format_time).unwrap_or_default();
                    if is_newer { format!("{s} (newer)") } else { s }
                };
                ui.label(t(c.src_modified, newer == 1));
                ui.label(t(c.dst_modified, newer == 2));
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(&mut job.apply_all, "Do this for all remaining clashes");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let replace = ui
                .add_enabled(
                    !mixed,
                    crate::ui::widgets::icon_text(crate::theme::glyph::SWAP, "Replace"),
                )
                .on_hover_text("The old one goes to the Recycle Bin when the drive has one")
                .on_disabled_hover_text("A folder and a file can't replace each other");
            if replace.clicked() {
                choice = Some(Resolution::Overwrite);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::NEXT,
                    "Skip",
                ))
                .clicked()
            {
                choice = Some(Resolution::Skip);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::COPY,
                    "Keep both",
                ))
                .on_hover_text("The new one gets a numbered name")
                .clicked()
            {
                choice = Some(Resolution::KeepBoth);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::CLOSE,
                    "Cancel",
                ))
                .clicked()
            {
                cancel = true;
            }
        });
    });

    ConflictOutcome { cancel, choice }
}

pub(super) enum ProgramsAction {
    Review,
    Close(bool),
    Back,
}

pub(super) fn programs_dialog(
    ctx: &egui::Context,
    programs: &crate::services::lock_holders::Programs,
    request: Option<&crate::services::lock_holders::Request>,
    guard: Option<&str>,
) -> Option<ProgramsAction> {
    let mut choice = None;
    let modal = Modal::new(Id::unique("program-close")).show(ctx, |ui| {
            ui.set_max_width(520.0);
        ui.heading(if programs.is_reading() {
            "Reviewing current programs"
        } else if programs.is_closing() {
            "Waiting for reviewed programs to exit"
        } else if programs.report().is_some() {
            "Program-close outcome"
        } else {
            "Close reviewed programs?"
        });
        if let Some(request) = request {
            ui.add(egui::Label::new(display_path(&request.path)).truncate().show_tooltip_when_elided(false))
                .on_hover_text(display_path(&request.path));
        }
        ui.label("Close programs asks the reviewed applications to close. End programs can lose unsaved work. Closing a console program may also affect other programs sharing its console.");
        if programs.is_busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if programs.is_closing() {
                    "Accepted work cannot be cancelled or replaced; waiting for actual exit."
                } else {
                    "Inspecting the original file and process identities."
                });
            });
        }
        if !programs.labels().is_empty() {
            let height = ui.text_style_height(&egui::TextStyle::Body);
            egui::ScrollArea::vertical().id_salt("reviewed-programs")
                .max_height(180.0)
                .show_rows(ui, height, programs.labels().len(), |ui, rows| {
                    for row in rows {
                        ui.add(egui::Label::new(&programs.labels()[row]).truncate().show_tooltip_when_elided(false))
                            .on_hover_text(&programs.labels()[row]);
                    }
                });
        } else if programs.can_confirm() {
            ui.label("No other eligible programs currently hold this file. Check again before retrying the original operation.");
        }
        if let Some(report) = programs.report() {
            ui.label(format!("{} reviewed programs confirmed exited during this request.", report.stopped));
        }
        if let Some(error) = programs.error() {
            egui::ScrollArea::vertical().id_salt("program-close-error")
                .max_height(160.0).show(ui, |ui| {
                    crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
                });
        }
        if let Some(error) = guard {
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let enabled = programs.can_confirm() && guard.is_none();
            if ui.add_enabled(enabled, Button::new(if programs.labels().is_empty() {
                "Check and retry"
            } else {
                "Close programs"
            })).clicked() {
                choice = Some(ProgramsAction::Close(false));
            }
            if ui.add_enabled(enabled && !programs.labels().is_empty(), Button::new(
                RichText::new("End programs").color(ui.visuals().error_fg_color)
            )).on_hover_text("Stops reviewed programs without asking them to save").clicked() {
                choice = Some(ProgramsAction::Close(true));
            }
            if ui.add_enabled(!programs.is_busy(), crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Review again")).clicked() {
                choice = Some(ProgramsAction::Review);
            }
            if ui.add_enabled(!programs.is_closing(), crate::ui::widgets::icon_text(crate::theme::glyph::BACK, "Back")).clicked() {
                choice = Some(ProgramsAction::Back);
            }
        });
    });
    if modal.should_close() && !programs.is_closing() {
        choice = Some(ProgramsAction::Back);
    }

    choice
}

#[derive(Default)]
pub(super) struct ErrorOutcome {
    pub(super) choice: Option<ErrorChoice>,
    pub(super) review: Option<crate::services::lock_holders::Request>,
}

pub(super) fn error_dialog(ctx: &egui::Context, job: &Job) -> ErrorOutcome {
    let Some((e, _)) = &job.error else {
        return ErrorOutcome::default();
    };
    let mut choice = None;
    let mut review = None;
    Modal::new(Id::unique(("error", job.id))).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.heading("Something went wrong");
        ui.label(e.message());
        if !e.holders.is_empty() {
            ui.label("Close it there, then choose Try again.");
        }
        if !e.detail.is_empty() {
            ui.label(RichText::new(&e.detail).weak().small());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::REFRESH,
                    "Try again",
                ))
                .clicked()
            {
                choice = Some(ErrorChoice::Retry);
            }
            if !e.holders.is_empty()
                && ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::CLOSE,
                        "Close programs…",
                    ))
                    .on_hover_text("Close the programs that have it open, then try again")
                    .clicked()
            {
                review = Some(crate::services::lock_holders::Request {
                    job: job.id,
                    path: e.path.clone(),
                });
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::NEXT,
                    "Skip",
                ))
                .clicked()
            {
                choice = Some(ErrorChoice::Skip);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::NEXT,
                    "Skip all",
                ))
                .on_hover_text("Skip this and any later errors in this operation")
                .clicked()
            {
                choice = Some(ErrorChoice::SkipAll);
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::CLOSE,
                    "Cancel",
                ))
                .clicked()
            {
                choice = Some(ErrorChoice::Cancel);
            }
        });
    });

    ErrorOutcome { choice, review }
}

pub(super) enum ToastAction {
    Undo(u64),
    Close,
}

pub(super) fn toast(
    ctx: &egui::Context,
    t: &Toast,
    history_block_reason: Option<&str>,
) -> Option<ToastAction> {
    let mut undo = None;
    let mut close = false;
    Area::new(Id::unique("toast"))
        .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -36.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(560.0);
                let message = crate::ui::message::parse(&t.text);
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(&message.summary).wrap());
                    if let Some(id) = t.undo
                        && ui
                            .add_enabled(
                                history_block_reason.is_none(),
                                crate::ui::widgets::icon_text(crate::theme::glyph::UNDO, "Undo"),
                            )
                            .on_hover_text("Ctrl+Z")
                            .on_disabled_hover_text(history_block_reason.unwrap_or_default())
                            .clicked()
                    {
                        undo = Some(id);
                    }
                    if crate::theme::icon_button_sized(
                        ui,
                        crate::theme::glyph::CLOSE,
                        true,
                        24.0,
                        10.0,
                    )
                    .on_hover_text("Dismiss")
                    .clicked()
                    {
                        close = true;
                    }
                });
                for d in t.details.iter().take(MAX_LISTED) {
                    crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, d);
                }
                if t.details.len() > MAX_LISTED {
                    ui.label(format!("…and {} more", t.details.len() - MAX_LISTED));
                }
                if let Some(details) = &message.details {
                    crate::ui::widgets::error_details(ui, details);
                }
            });
        });
    if !t.sticky {
        ctx.request_repaint_after(TOAST_TIME.saturating_sub(t.at.elapsed()));
    }

    if let Some(id) = undo {
        Some(ToastAction::Undo(id))
    } else if close {
        Some(ToastAction::Close)
    } else {
        None
    }
}

fn list_paths(ui: &mut Ui, paths: &[std::path::PathBuf]) {
    for p in paths.iter().take(MAX_LISTED) {
        ui.label(RichText::new(format!("  • {}", display_name(p))).weak());
    }
    if paths.len() > MAX_LISTED {
        ui.label(RichText::new(format!("  …and {} more", paths.len() - MAX_LISTED)).weak());
    }
}

pub(crate) enum RenameResult {
    Commit,
    Cancel,
}

/// The inline name editor shown in place of a file name.
pub(crate) fn rename_field(ui: &mut Ui, r: &mut Rename, id: Id) -> Option<RenameResult> {
    let (esc, enter) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
    let resp = ui.add(
        TextEdit::singleline(&mut r.text)
            .id(id)
            .desired_width(f32::INFINITY),
    );
    if std::mem::take(&mut r.focus) {
        resp.request_focus();
        // Select the name without its extension, as Explorer does.
        let stem = split_ext(&r.text, r.is_dir).0.chars().count();
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(stem))));
            state.store(ui.ctx(), id);
        }
        return None;
    }
    if resp.lost_focus() {
        return Some(if esc && !enter {
            RenameResult::Cancel
        } else {
            RenameResult::Commit
        });
    }
    None
}
