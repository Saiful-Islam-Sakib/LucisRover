use super::App;
use eframe::egui::{self, Button, Id, Modal};

impl App {
    pub(crate) fn quit_dialog(&mut self, ctx: &egui::Context) {
        enum Choice {
            Save,
            Discard,
            Finish,
            CloudAnyway,
            CloudForce,
            WithoutSaving,
            WhenDone,
            Keep,
        }
        let work = self.work_status();
        let saving = work.saving;
        let unsaved = work.unsaved;
        let transfers = work.transfers;
        let programs = work.programs;
        let archive = work.archive;
        let properties = work.properties;
        let launches = work.launches;
        let shell = work.shell;
        let inventory = work.inventory;
        let administrator_health = work.administrator_health;
        let health = work.health;
        let storage = work.storage;
        let storage_persistence = work.storage_persistence;
        let cloud_persistence = work.cloud_persistence;
        let configuration_persistence = work.configuration_persistence;
        let cloud_configuration = work.cloud_configuration;
        let cloud_mounts = work.cloud_mounts;
        let network_reads = work.network_reads;
        let network_connection = work.network_connection;
        let plugin_columns = work.plugin_columns;
        let plugin_discovery = work.plugin_discovery;
        let plugin_action = work.plugin_action;
        let component_installation = work.component_installation;
        let component_reads = work.component_reads;
        let app_update = work.app_update;
        let terminal = work.terminal;
        let persistence = work.persistence_pending();
        let closing = self.features.ops.quitting;
        let t = crate::theme::Theme::get(ctx);
        // Everything still running, in words, as Activity lists it.
        let mut running: Vec<String> = self.features.ops.active().map(|job| job.title()).collect();
        running.extend(work.labels().into_iter().map(str::to_owned));
        if cloud_mounts {
            running.push(if self.preferences.settings.cloud_keep_connected {
                "Cloud drive being disconnected".to_owned()
            } else {
                "Cloud drives: uploads finish, then they disconnect".to_owned()
            });
        }
        if terminal {
            running.push("Terminal session".to_owned());
        }
        let mut choice = None;
        let r = Modal::new(Id::unique("quit-dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            let count = running.len();
            let heading = if !closing && !unsaved && !persistence && count > 0 {
                Some(if count == 1 {
                    "1 task is still running".to_owned()
                } else {
                    format!("{count} tasks are still running")
                })
            } else {
                None
            };
            if let Some(heading) = heading {
                ui.heading(heading);
            } else { ui.heading(if saving { "Files are still saving" } else if unsaved {
                "The comparison has unsaved changes"
            } else if persistence { "Application data hasn't been saved" }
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
            else { "Transfers are still running" }); }
            if count > 0 {
                egui::Frame::new()
                    .stroke(egui::Stroke::new(1.0, t.stroke))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (i, item) in running.iter().enumerate() {
                            if i > 0 {
                                ui.separator();
                            }
                            ui.label(egui::RichText::new(item).color(t.text));
                        }
                    });
                ui.add_space(4.0);
            }
            ui.scope(|ui| {
            ui.style_mut().override_text_style = Some(egui::TextStyle::Small);
            ui.visuals_mut().override_text_color = Some(t.muted);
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
                ui.label("Waiting for native menus, Properties, creating-thread windows and cooperating shell references. Close native dialogs to continue; Keep running retains them. Arbitrary external extension or launched-program completion is not guaranteed.");
                if let Some(waiting) = self.services.shell.waiting() {
                    match waiting {
                        Ok(waiting) => {
                            ui.label(format!("Windows still owns {} shell reference(s) and {} creating-thread window(s).", waiting.references, waiting.windows));
                        }
                        Err(error) => { ui.label(error); }
                    }
                }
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
                if self.preferences.settings.cloud_keep_connected {
                    ui.label("Other cloud drives stay connected after closing. This one is disconnecting or couldn't be kept running; closing waits for it. If it takes too long, Force disconnect ends it now.");
                } else {
                    ui.label("Closing waits for cloud drives to finish uploading and disconnect. Lucis Rover can't tell whether a program has a file open on a writable drive, so those stay connected: save and close files on them, then choose Disconnect drives anyway. Uploads still finish first, cached files are kept, and a failure pauses closing. To leave drives connected instead, turn on Settings › Appearance › Keep cloud drives connected after closing.");
                }
                if let Some(problem) = self.features.cloud.disconnect_problem() {
                    ui.colored_label(ui.visuals().warn_fg_color, problem);
                }
            }
            if network_connection {
                ui.label("Accepted sign-in, mapping and disconnect requests must return before closing. Respond to the Windows credential prompt if one is open. Keep running retains the original request; started connection changes are not forcibly cancelled.");
            }
            if storage {
                ui.label("Accepted eject, disk, image and Linux mount requests must return and save their outcomes before closing. Respond to any administrator prompt. Keep running retains the original request; started storage changes are not forcibly cancelled.");
            }
            if persistence {
                ui.label("Closing waits until application data is saved. Fix the storage problem and retry, or keep the app running.");
                if configuration_persistence {
                    ui.label("Settings, navigation, bookmarks, tags, workspaces, searches and operation history/queues must be saved. Configuration recovery retains original files and live changes.");
                    for issue in self.persistence.issues() {
                        if let Some(error) = issue.error {
                            ui.label(format!("{}: {error}", issue.name));
                        }
                    }
                }
                if let Some(error) = self.features.ops.journal_error() {
                    ui.label(format!("Undo history: {error}"));
                }
                if let Some(error) = self.features.ops.queue_error() {
                    ui.label(format!("Unfinished transfers: {error}"));
                }
                if storage_persistence {
                    ui.label("Linux mount state must also be saved before closing.");
                    if let Some(error) = self.features.storage.persistence_error() {
                        ui.label(error);
                    }
                }
                if cloud_persistence {
                    ui.label("Cloud connection metadata must also be saved before closing. Retrying this save does not replay a configuration or mount action.");
                    if let Some(error) = self.features.cloud.persistence_error() {
                        ui.label(error);
                    }
                }
            }
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if !closing && !unsaved && !persistence && (transfers || !work.labels().is_empty()) && crate::ui::widgets::primary_button(ui, &t, crate::theme::glyph::CHECK, "Close when done").on_hover_text("Minimizes the window and closes the app once this work has finished.").clicked() {
                    choice = Some(Choice::WhenDone);
                }
                if unsaved && !saving {
                    if ui.add_enabled(!properties && !work.storage_changes && !network_connection && !plugin_action && !component_installation, crate::ui::widgets::icon_text(crate::theme::glyph::SAVE, "Save changes and close")).clicked() {
                        choice = Some(Choice::Save);
                    }
                    if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Discard changes and close")).clicked() {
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
                if cloud_mounts
                    && self.features.cloud.disconnect_refused()
                    && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Disconnect drives anyway and close")).on_hover_text(
                        "Waits for uploads to finish, then stops writable cloud drives. Save and close files open on them first: a program still writing to one would lose those changes."
                    ).clicked()
                {
                    choice = Some(Choice::CloudAnyway);
                }
                if cloud_mounts
                    && self.features.cloud.can_force_disconnect()
                    && ui
                        .add(crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Force disconnect and close"))
                        .on_hover_text(crate::features::cloud::view::FORCE_HINT)
                        .clicked()
                {
                    choice = Some(Choice::CloudForce);
                }
                if persistence
                    && self.persistence.can_close_without_saving()
                    && !work.operation_persistence
                    && !storage_persistence
                    && !cloud_persistence
                    && ui
                        .add(crate::ui::widgets::icon_text(crate::theme::glyph::CLOSE, "Close without saving"))
                        .on_hover_text("The configuration files on disk stay exactly as they are; only this window's unsaved changes to them are lost.")
                        .clicked()
                {
                    choice = Some(Choice::WithoutSaving);
                }
                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::PLAY, "Keep running")).clicked() {
                    choice = Some(Choice::Keep);
                }
            });
        });
        match choice {
            Some(Choice::Save) => {
                if let Some(comparison) = &mut self.features.file_diff {
                    comparison.save_all(&crate::ui::repaint::wake(ctx));
                }
                self.quit_cancelling_jobs();
            }
            Some(Choice::Discard) => {
                self.close_file_diff();
                self.quit_cancelling_jobs();
            }
            Some(Choice::Finish) => self.quit_cancelling_jobs(),
            Some(Choice::CloudAnyway) => {
                self.features.cloud.disconnect_all_anyway();
                self.quit_cancelling_jobs();
            }
            Some(Choice::CloudForce) => {
                self.features.cloud.force_disconnect_all();
                self.quit_cancelling_jobs();
            }
            Some(Choice::WithoutSaving) => {
                self.persistence.abandon_failed();
                self.quit_cancelling_jobs();
            }
            Some(Choice::WhenDone) => self.close_when_done(ctx),
            Some(Choice::Keep) => self.cancel_quit(),
            None if r.should_close() => self.cancel_quit(),
            None => {}
        }
    }
}
