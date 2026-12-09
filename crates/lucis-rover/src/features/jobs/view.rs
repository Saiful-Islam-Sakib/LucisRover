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
        if self.ops.programs.is_busy()
            || self.ops.programs.error().is_some()
            || self.ops.programs.report().is_some()
        {
            ui.horizontal(|ui| {
                ui.label(if self.ops.programs.is_closing() {
                    "Windows program-close request is still running"
                } else if self.ops.programs.is_reading() {
                    "Windows program review is still running"
                } else {
                    "Windows program request has a retained outcome"
                });
                if ui
                    .add_enabled(
                        !self.ops.programs.is_reading(),
                        Button::new("Show request").small(),
                    )
                    .clicked()
                    && let Err(error) = self.ops.programs.reopen()
                {
                    self.notify(error);
                }
            });
        }
        let queued = self.ops.queued();
        if queued > 0 || self.ops.held {
            ui.horizontal(|ui| {
                let held = self.ops.held;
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
        for job in self.ops.active() {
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
                    let text = if self.ops.held && !job.forced() {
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
            && let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id)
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
        if self.ops.busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Transfers left unfinished when the app last closed.
    fn saved_transfers(&mut self, ui: &mut Ui) {
        if self.ops.saved.is_empty() {
            return;
        }
        let mut resume = false;
        let mut discard = None;
        let n = self.ops.saved.len() as u64;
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
                    .add_enabled(!self.ops.busy(), Button::new("Resume").small())
                    .on_hover_text("Plan them again and start; files already copied are skipped")
                    .clicked()
                {
                    resume = true;
                }
            });
        });
        for (i, t) in self.ops.saved.iter().enumerate() {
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
        if self.ops.confirm_quit {
            self.quit_dialog(ctx);
        } else if self.ops.programs.visible() {
            self.programs_dialog(ctx);
        } else if self.ops.confirm.is_some() {
            self.delete_dialog(ctx);
        } else if let Some(i) = self.ops.jobs.iter().position(|j| j.error.is_some()) {
            self.error_dialog(ctx, i);
        } else if let Some(i) = self.ops.jobs.iter().position(|j| j.conflict.is_some()) {
            self.conflict_dialog(ctx, i);
        } else if let Some(i) = self.ops.jobs.iter().position(|j| j.phase == Phase::Review) {
            self.review_dialog(ctx, i);
        }
    }

    fn quit_dialog(&mut self, ctx: &egui::Context) {
        enum Choice {
            Save,
            Discard,
            Finish,
            Keep,
        }
        let saving = self.file_diff_saving();
        let unsaved = self.file_diff_dirty();
        let transfers = self.ops.jobs_running();
        let programs = self.ops.programs.is_busy();
        let archive = self.archive.opening();
        let properties = self.props.is_editing();
        let launches = self.external_launches.is_busy();
        let shell = self.shell.is_busy();
        let inventory = self.storage.inventory_running();
        let administrator_health = self.drive_health.administrator_running();
        let health = self.drive_health.native_running();
        let storage = self.storage.actions_running();
        let storage_persistence = self.storage.persistence_pending();
        let cloud_persistence = self.cloud.persistence_pending();
        let cloud_configuration = self.cloud.configuration_running();
        let cloud_mounts = self.cloud.mounts_running();
        let network_reads = self.network.reads_running();
        let network_connection = self.network.connections_running();
        let plugin_columns = self.plugins.columns.is_busy();
        let plugin_discovery = self.plugins.discovery_running();
        let plugin_action = self.plugins.actions_running();
        let component_installation = self.components.installing();
        let component_reads = self.components.reads_running();
        let app_update = self.updater.is_busy();
        let terminal = self.terminal_busy();
        let persistence =
            self.ops.persistence_pending() || storage_persistence || cloud_persistence;
        let closing = self.ops.quitting;
        let mut choice = None;
        let r = Modal::new(Id::unique("quit-dialog")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(if saving { "Files are still saving" } else if unsaved {
                "The comparison has unsaved changes"
            } else if persistence { "Application operation data hasn't been saved" }
            else if programs { "A Windows program request is still running" }
            else if storage { "A storage request is still running" }
            else if network_connection { "A network connection request is still running" }
            else if plugin_action { "A plugin request is still running" }
            else if component_installation { "A component request is still running" }
            else if app_update { "An app update request is still running" }
            else if terminal && closing { "Ending the terminal session" }
            else if terminal { "The terminal is still active" }
            else if cloud_configuration { "A cloud configuration request is still running" }
            else if cloud_mounts && closing { "Disconnecting cloud drives" }
            else if cloud_mounts { "Cloud drives are still active" }
            else if properties { "Properties changes are still applying" }
            else if launches { "Applications are still opening" }
            else if shell { "Windows shell requests are still running" }
            else if administrator_health { "An administrator health read is still running" }
            else if inventory && closing { "Stopping storage discovery" }
            else if health && closing { "Stopping drive-health discovery" }
            else if network_reads && closing { "Stopping network discovery" }
            else if plugin_discovery && closing { "Stopping plugin discovery" }
            else if component_reads && closing { "Stopping component checks" }
            else if closing { "Stopping file operations" }
            else if archive { "Archive files are still opening" }
            else { "Transfers are still running" });
            if transfers {
                ui.label(if closing {
                    "Waiting for file operations to finish and record their outcomes. Started native calls may need time to return. You can keep the app running without losing the saved transfer list."
                } else {
                    "Closing stops transfers. Files already copied stay where they are, and the \
                     unfinished transfers are listed next time so you can resume them."
                });
            }
            if programs {
                ui.label("Closing cancels an unconfirmed review, but an accepted program-close request must finish and retain its outcome. Keep running does not abandon or repeat accepted work.");
            }
            if saving {
                ui.label("Started saves must finish before closing. If a save fails, the comparison stays open with its unsaved changes.");
            } else if unsaved {
                ui.label("Save or discard the file comparison's changes before closing. Failed saves keep your changes available.");
            }
            if archive {
                ui.label(if closing {
                    "Waiting for archive extraction, temporary-file cleanup and any application launch already in progress to finish."
                } else {
                    "Closing cancels pending archive-file opens. An application launch that already started must finish before the app closes."
                });
            }
            if properties {
                ui.label("Accepted attribute, Unblock and Linux permission changes must finish before closing. A failure pauses closing so its outcome can be inspected.");
            }
            if launches {
                ui.label("Accepted application launches must return before closing. A native Open with or administrator prompt may need your response. Already launched applications keep running independently.");
            }
            if shell {
                ui.label("Waiting for accepted native menus, Properties and shell commands to return. Close a native menu or respond to its dialog to continue. Shell extensions may continue their own asynchronous work after returning.");
            }
            if inventory {
                ui.label("Closing cancels pending storage and WSL discovery reads and waits for their actual exit. An executing native disk query may need time to return.");
            }
            if administrator_health {
                ui.label("The accepted read-only administrator request must return before closing. Respond to its Windows permission prompt if one is open. Keep running retains the request.");
            }
            if health {
                ui.label("Closing cancels native drive-health discovery and waits for the executing native query to return.");
            }
            if network_reads {
                ui.label("Closing cancels computer/share discovery and waits for executing native queries to return. Keep running safely resumes interrupted reads.");
            }
            if plugin_columns {
                ui.label("Closing cancels plugin column reads and waits for executing file/preview code to return. Keep running can request the visible cells again without overlapping the old worker.");
            }
            if plugin_action {
                ui.label("Closing waits for accepted plugin actions, sample installation and folder creation rather than abandoning them. Completed sample packages are retained after partial failure. Hidden scripts keep their five-minute/output bounds; windowed programs run independently after dispatch.");
            }
            if plugin_discovery {
                ui.label("Closing cancels plugin discovery and waits for executing reads or Wasm compilation to return. Keep running can safely resume the latest request.");
            }
            if component_installation {
                ui.label("Accepted component installers and Windows setting changes must finish before closing. Respond to any administrator prompt. Keep running retains the original request; started installers are not forcibly cancelled.");
            }
            if component_reads {
                ui.label("Closing cancels component/version checks and waits for their actual exit. Keep running can safely resume interrupted reads.");
            }
            if app_update {
                ui.label("Closing waits for accepted app checks, downloads, installation, version switching and cleanup to finish. Keep running retains the original request; a failure pauses closing.");
            }
            if terminal {
                ui.label("Closing ends the owned shell and its console, which can interrupt running terminal commands. The app waits for the original process, output reader and input/console workers to exit. Native console calls may need time; Keep running retains any shutdown already started.");
            }
            if cloud_configuration {
                ui.label("Accepted cloud configuration writes and deletion readback must finish and record their outcomes before closing. Respond to browser sign-in if one is open. Keep running retains the original request; started configuration writes are not forcibly cancelled.");
            }
            if cloud_mounts {
                ui.label("Closing waits for confirmed read-only VFS uploads, graceful stop and actual process exit. Writable drives remain running when open-writer safety cannot be proved; no forced disconnect is performed. Cached data is retained and a failure pauses closing.");
            }
            if network_connection {
                ui.label("Accepted sign-in, mapping and disconnect requests must return before closing. Respond to the Windows credential prompt if one is open. Keep running retains the original request; started connection changes are not forcibly cancelled.");
            }
            if storage {
                ui.label("Accepted eject, disk, image and Linux mount requests must return and save their outcomes before closing. Respond to any administrator prompt. Keep running retains the original request; started storage changes are not forcibly cancelled.");
            }
            if persistence {
                ui.label("Closing waits until application operation data is saved. Fix the storage problem and retry, or keep the app running.");
                if let Some(error) = &self.ops.journal_error {
                    ui.label(format!("Undo history: {error}"));
                }
                if let Some(error) = &self.ops.queue_error {
                    ui.label(format!("Unfinished transfers: {error}"));
                }
                if storage_persistence {
                    ui.label("Linux mount state must also be saved before closing.");
                    if let Some(error) = self.storage.persistence_error() {
                        ui.label(error);
                    }
                }
                if cloud_persistence {
                    ui.label("Cloud connection metadata must also be saved before closing. Retrying this save does not replay a configuration or mount action.");
                    if let Some(error) = self.cloud.persistence_error() {
                        ui.label(error);
                    }
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if unsaved && !saving {
                    if ui.add_enabled(!properties && !self.storage.changing_storage() && !network_connection && !plugin_action && !component_installation, Button::new("Save changes and close")).clicked() {
                        choice = Some(Choice::Save);
                    }
                    if ui.button("Discard changes and close").clicked() {
                        choice = Some(Choice::Discard);
                    }
                } else if ui.add_enabled(!closing || persistence, Button::new(
                    if closing && !persistence { "Waiting for operations..." }
                    else if saving { "Finish saves and close" }
                    else if persistence { "Retry saving and close" }
                    else if programs { "Finish program request and close" }
                    else if storage { "Finish storage request and close" }
                    else if network_connection { "Finish network request and close" }
                    else if plugin_action { "Finish plugin request and close" }
                    else if component_installation { "Finish component request and close" }
                    else if cloud_configuration { "Finish cloud request and close" }
                    else if cloud_mounts { "Disconnect cloud drives and close" }
                    else if terminal && !transfers { "End terminal and close" }
                    else if properties { "Finish Properties changes and close" }
                    else if launches && !transfers { "Finish application launches and close" }
                    else if shell && !transfers { "Finish Windows shell requests and close" }
                    else if administrator_health && !transfers { "Finish administrator health read and close" }
                    else if archive && !transfers { "Cancel archive opens and close" }
                    else { "Cancel transfers and close" }
                )).clicked() {
                    choice = Some(Choice::Finish);
                }
                if ui.button("Keep running").clicked() {
                    choice = Some(Choice::Keep);
                }
            });
        });
        match choice {
            Some(Choice::Save) => {
                if let Some(comparison) = &mut self.file_diff {
                    comparison.save_all(&crate::ui::repaint::wake(ctx));
                }
                self.quit_cancelling_jobs();
            }
            Some(Choice::Discard) => {
                self.close_file_diff();
                self.quit_cancelling_jobs();
            }
            Some(Choice::Finish) => self.quit_cancelling_jobs(),
            Some(Choice::Keep) => self.cancel_quit(),
            None if r.should_close() => self.cancel_quit(),
            None => {}
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.ops.confirm else { return };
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
            Some(false) => self.ops.confirm = None,
            None if r.should_close() => self.ops.confirm = None,
            None => {}
        }
    }

    fn review_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.ops.jobs[i];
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
        let job = &mut self.ops.jobs[i];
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
        let request = self.ops.programs.request().cloned();
        let guard = self
            .cloud
            .ensure_programs_can_close(self.ops.programs.process_ids())
            .err();
        let mut choice = None;
        let modal = Modal::new(Id::unique("program-close")).show(ctx, |ui| {
            let programs = &self.ops.programs;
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
        if modal.should_close() && !self.ops.programs.is_closing() {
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
                if let Err(error) = self.ops.programs.dismiss() {
                    self.notify(error);
                }
            }
            None => {}
        }
    }

    fn error_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.ops.jobs[i];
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
        let Some(t) = &self.ops.toast else { return };
        if !t.sticky && t.at.elapsed() >= TOAST_TIME {
            self.ops.toast = None;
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
                                    self.ops.history_block_reason().is_none(),
                                    Button::new("Undo"),
                                )
                                .on_hover_text("Ctrl+Z")
                                .on_disabled_hover_text(
                                    self.ops.history_block_reason().unwrap_or_default(),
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
            self.ops.toast = None;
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
