//! Drawing for file operations: the transfer panel, the preview / conflict / error / confirm
//! dialogs, the result toast with Undo, the drop overlay, and the inline rename field.

use eframe::egui::{
    self, Align, Align2, Area, Button, Color32, Id, Key, Layout, Modal, ProgressBar, RichText,
    TextEdit, Ui,
    text::{CCursor, CCursorRange},
};
use lucis_rover_core::{format::format_size, path::display_path};
use lucis_rover_ops::{
    exec::{ErrorChoice, Policy, Resolution},
    names::split_ext,
    plan::{Kind, display_name},
};

use crate::{
    app::App,
    jobs::{Phase, Rename, TOAST_TIME, What, items},
    ui::formatting::format_time,
};

const MAX_LISTED: usize = 6;

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn eta_text(secs: f64) -> String {
    let s = secs.round() as u64;
    match s {
        0..=59 => format!("{s} s left"),
        60..=3599 => format!("{} min left", s.div_ceil(60)),
        _ => format!("{} h {} min left", s / 3600, (s % 3600) / 60),
    }
}

impl App {
    // ---- transfer panel -------------------------------------------------------------

    pub(crate) fn transfers_panel(&mut self, ui: &mut Ui) {
        let mut cancel = None;
        let mut force = None;
        let mut reorder = None;
        self.saved_transfers(ui);
        if self.features.ops.programs.is_busy()
            || self.features.ops.programs.error().is_some()
            || self.features.ops.programs.report().is_some()
        {
            ui.horizontal(|ui| {
                ui.label(if self.features.ops.programs.is_closing() {
                    "Windows program-close request is still running"
                } else if self.features.ops.programs.is_reading() {
                    "Windows program review is still running"
                } else {
                    "Windows program request has a retained outcome"
                });
                if ui
                    .add_enabled(
                        !self.features.ops.programs.is_reading(),
                        Button::new("Show request").small(),
                    )
                    .clicked()
                    && let Err(error) = self.features.ops.programs.reopen()
                {
                    self.notify(error);
                }
            });
        }
        let queued = self.features.ops.queued();
        if queued > 0 || self.features.ops.held {
            ui.horizontal(|ui| {
                let held = self.features.ops.held;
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
                    let (label, tip) = if held {
                        ("▶ Run queue", "Let waiting transfers start")
                    } else {
                        (
                            "⏸ Hold queue",
                            "Keep waiting transfers from starting; running ones go on",
                        )
                    };
                    if ui.small_button(label).on_hover_text(tip).clicked() {
                        self.set_queue_held(!held);
                    }
                });
            });
        }
        let mut position = 0;
        for job in self.features.ops.active() {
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
                    if ui.small_button("✕").on_hover_text("Cancel").clicked() {
                        cancel = Some(job.id);
                    }
                    if job.phase == Phase::Running {
                        let paused = job.control.is_paused();
                        let label = if paused { "▶" } else { "⏸" };
                        let tip = if paused { "Resume" } else { "Pause" };
                        if ui.small_button(label).on_hover_text(tip).clicked() {
                            job.control.set_paused(!paused);
                        }
                    }
                    if job.phase == Phase::Queued {
                        if ui
                            .small_button("Start now")
                            .on_hover_text("Run at the same time as the transfer using this drive")
                            .clicked()
                        {
                            force = Some(job.id);
                        }
                        if queued > 1 {
                            if ui
                                .add_enabled(nth < queued, Button::new("▼").small())
                                .on_hover_text("Later in the queue")
                                .clicked()
                            {
                                reorder = Some((job.id, false));
                            }
                            if ui
                                .add_enabled(nth > 1, Button::new("▲").small())
                                .on_hover_text("Earlier in the queue")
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
                    let text = if self.features.ops.held && !job.forced() {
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
                    ui.add(ProgressBar::new(fraction.clamp(0.0, 1.0)).text(info));
                    if !p.current.as_os_str().is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(display_path(&p.current)).weak().small(),
                            )
                            .truncate(),
                        );
                    }
                }
            }
        }
        ui.add_space(4.0);
        if let Some(id) = cancel
            && let Some(job) = self.features.ops.jobs.iter_mut().find(|j| j.id == id)
        {
            job.cancel();
            if job.phase == Phase::Queued {
                self.drop_job(id);
            }
        }
        if let Some(id) = force {
            self.force_start(id);
        }
        if let Some((id, up)) = reorder {
            self.move_queued(id, up);
        }
        if self.features.ops.busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Transfers left unfinished when the app last closed.
    fn saved_transfers(&mut self, ui: &mut Ui) {
        if self.features.ops.saved.is_empty() {
            return;
        }
        let mut resume = false;
        let mut discard = None;
        let n = self.features.ops.saved.len() as u64;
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
                    .small_button("Discard")
                    .on_hover_text("Forget them")
                    .clicked()
                {
                    discard = Some(None);
                }
                if ui
                    .add_enabled(!self.features.ops.busy(), Button::new("Resume").small())
                    .on_hover_text("Plan them again and start; files already copied are skipped")
                    .clicked()
                {
                    resume = true;
                }
            });
        });
        for (i, t) in self.features.ops.saved.iter().enumerate() {
            ui.horizontal(|ui| {
                let mut text = t.title();
                if t.interrupted {
                    text.push_str(" (interrupted)");
                }
                ui.add(egui::Label::new(RichText::new(text).weak()).truncate())
                    .on_hover_text(display_path(&t.dest));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("✕")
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
            self.resume_saved();
        } else if let Some(which) = discard {
            self.discard_saved(which);
        }
    }

    // ---- dialogs --------------------------------------------------------------------

    pub(crate) fn ops_dialogs(&mut self, ctx: &egui::Context) {
        if self.features.ops.confirm_quit {
            self.quit_dialog(ctx);
        } else if self.features.ops.programs.visible() {
            self.programs_dialog(ctx);
        } else if self.features.ops.confirm.is_some() {
            self.delete_dialog(ctx);
        } else if let Some(i) = self
            .features
            .ops
            .jobs
            .iter()
            .position(|j| j.error.is_some())
        {
            self.error_dialog(ctx, i);
        } else if let Some(i) = self
            .features
            .ops
            .jobs
            .iter()
            .position(|j| j.conflict.is_some())
        {
            self.conflict_dialog(ctx, i);
        } else if let Some(i) = self
            .features
            .ops
            .jobs
            .iter()
            .position(|j| j.phase == Phase::Review)
        {
            self.review_dialog(ctx, i);
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.features.ops.confirm else {
            return;
        };
        let mut choice = None;
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        let r = Modal::new(Id::unique("delete-dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            if c.recycle {
                ui.heading(format!("Move {} to the Recycle Bin?", items(&c.paths)));
                ui.label("You can restore them from the Recycle Bin or with Ctrl+Z.");
            } else if c.no_bin {
                ui.heading(format!("Permanently delete {}?", items(&c.paths)));
                ui.label("This drive has no Recycle Bin, so this can't be undone.");
            } else {
                ui.heading(format!("Permanently delete {}?", items(&c.paths)));
                ui.label(if c.paths.len() == 1 {
                    "It won't go to the Recycle Bin, so this can't be undone."
                } else {
                    "They won't go to the Recycle Bin, so this can't be undone."
                });
            }
            list_paths(ui, &c.paths);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let del = if c.recycle {
                    ui.add(Button::new("Move to Recycle Bin"))
                } else {
                    ui.add(
                        Button::new(RichText::new("Delete permanently").color(Color32::WHITE))
                            .fill(Color32::from_rgb(170, 40, 40)),
                    )
                };
                if del.clicked() || enter {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => self.delete_confirmed(),
            Some(false) => self.features.ops.confirm = None,
            None if r.should_close() => self.features.ops.confirm = None,
            None => {}
        }
    }

    fn review_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let Some(plan) = &job.plan else { return };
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
                ui.label(
                    RichText::new(format!("⚠ {}", p.message())).color(ui.visuals().warn_fg_color),
                );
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
                    if ui.button("Close").clicked() || enter {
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
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => self.approve_job(id),
            Some(false) => self.drop_job(id),
            None if r.should_close() => self.drop_job(id),
            None => {}
        }
    }

    fn conflict_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let Some((c, _)) = &job.conflict else { return };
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
                    .add_enabled(!mixed, Button::new("Replace"))
                    .on_hover_text("The old one goes to the Recycle Bin when the drive has one")
                    .on_disabled_hover_text("A folder and a file can't replace each other");
                if replace.clicked() {
                    choice = Some(Resolution::Overwrite);
                }
                if ui.button("Skip").clicked() {
                    choice = Some(Resolution::Skip);
                }
                if ui
                    .button("Keep both")
                    .on_hover_text("The new one gets a numbered name")
                    .clicked()
                {
                    choice = Some(Resolution::KeepBoth);
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            job.cancel();
        } else if let Some(res) = choice
            && let Some((_, reply)) = job.conflict.take()
        {
            let _ = reply.send((res, job.apply_all));
        }
    }

    fn programs_dialog(&mut self, ctx: &egui::Context) {
        enum Choice {
            Review,
            Close(bool),
            Back,
        }
        let request = self.features.ops.programs.request().cloned();
        let guard = self
            .features
            .cloud
            .ensure_programs_can_close(self.features.ops.programs.process_ids())
            .err();
        let mut choice = None;
        let modal = Modal::new(Id::unique("program-close")).show(ctx, |ui| {
            let programs = &self.features.ops.programs;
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
            if let Some(request) = &request {
                ui.add(egui::Label::new(display_path(&request.path)).truncate())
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
                            ui.add(egui::Label::new(&programs.labels()[row]).truncate())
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
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    });
            }
            if let Some(error) = &guard {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let enabled = programs.can_confirm() && guard.is_none();
                if ui.add_enabled(enabled, Button::new(if programs.labels().is_empty() {
                    "Check and retry"
                } else {
                    "Close programs"
                })).clicked() {
                    choice = Some(Choice::Close(false));
                }
                if ui.add_enabled(enabled && !programs.labels().is_empty(), Button::new(
                    RichText::new("End programs").color(ui.visuals().error_fg_color)
                )).on_hover_text("Stops reviewed programs without asking them to save").clicked() {
                    choice = Some(Choice::Close(true));
                }
                if ui.add_enabled(!programs.is_busy(), Button::new("Review again")).clicked() {
                    choice = Some(Choice::Review);
                }
                if ui.add_enabled(!programs.is_closing(), Button::new("Back")).clicked() {
                    choice = Some(Choice::Back);
                }
            });
        });
        if modal.should_close() && !self.features.ops.programs.is_closing() {
            choice = Some(Choice::Back);
        }
        match choice {
            Some(Choice::Review) => {
                if let Some(request) = request {
                    self.review_programs(request);
                } else {
                    self.notify("The original program request is unavailable.");
                }
            }
            Some(Choice::Close(force)) => self.confirm_programs(force),
            Some(Choice::Back) => {
                if let Err(error) = self.features.ops.programs.dismiss() {
                    self.notify(error);
                }
            }
            None => {}
        }
    }

    fn error_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let Some((e, _)) = &job.error else { return };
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
                if ui.button("Try again").clicked() {
                    choice = Some(ErrorChoice::Retry);
                }
                if !e.holders.is_empty()
                    && ui
                        .button("Close programs…")
                        .on_hover_text("Close the programs that have it open, then try again")
                        .clicked()
                {
                    review = Some(crate::services::lock_holders::Request {
                        job: job.id,
                        path: e.path.clone(),
                    });
                }
                if ui.button("Skip").clicked() {
                    choice = Some(ErrorChoice::Skip);
                }
                if ui
                    .button("Skip all")
                    .on_hover_text("Skip this and any later errors in this operation")
                    .clicked()
                {
                    choice = Some(ErrorChoice::SkipAll);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(ErrorChoice::Cancel);
                }
            });
        });
        if let Some(c) = choice {
            if c == ErrorChoice::Cancel {
                job.control.cancel();
            }
            if let Some((_, reply)) = job.error.take() {
                let _ = reply.send(c);
            }
        }
        if let Some(request) = review {
            self.review_programs(request);
        }
    }

    // ---- toast and overlay ----------------------------------------------------------

    pub(crate) fn toast(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.features.ops.toast else {
            return;
        };
        if !t.sticky && t.at.elapsed() >= TOAST_TIME {
            self.features.ops.toast = None;
            return;
        }
        let mut undo = None;
        let mut close = false;
        Area::new(Id::unique("toast"))
            .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -36.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(560.0);
                    ui.horizontal(|ui| {
                        ui.label(&t.text);
                        if let Some(id) = t.undo
                            && ui
                                .add_enabled(
                                    self.features.ops.history_block_reason().is_none(),
                                    Button::new("Undo"),
                                )
                                .on_hover_text("Ctrl+Z")
                                .on_disabled_hover_text(
                                    self.features.ops.history_block_reason().unwrap_or_default(),
                                )
                                .clicked()
                        {
                            undo = Some(id);
                        }
                        if ui.small_button("✕").clicked() {
                            close = true;
                        }
                    });
                    for d in t.details.iter().take(MAX_LISTED) {
                        ui.label(RichText::new(d).color(ui.visuals().warn_fg_color));
                    }
                    if t.details.len() > MAX_LISTED {
                        ui.label(format!("…and {} more", t.details.len() - MAX_LISTED));
                    }
                });
            });
        if !t.sticky {
            ctx.request_repaint_after(TOAST_TIME.saturating_sub(t.at.elapsed()));
        }
        if let Some(id) = undo {
            self.undo_entry(id);
        } else if close {
            self.features.ops.toast = None;
        }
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
