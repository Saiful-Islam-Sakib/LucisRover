//! Application-wide close admission, persistence and owned-work completion.

use super::App;
use eframe::egui;
use std::time::Duration;

mod view;

#[derive(Clone, Copy)]
enum CloseStage {
    Request,
    Finish,
}

impl App {
    fn block_accepted_work(&mut self, stage: CloseStage) {
        self.features.ops.programs.block_new();
        self.features.archive.block_openings();
        self.features.archive.shutdown_catalog();
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                if let Some(archive) = &mut tab.archive {
                    archive.shutdown_catalog();
                }
            }
        }
        self.features.props.block_edits();
        self.services.external_launches.block_new();
        self.services.shell.block_new();
        self.features.drive_health.block_new();
        self.features.storage.block_actions();
        if matches!(stage, CloseStage::Request) {
            self.features.network.close_reads();
        }
        self.features.network.block_connections();
        self.features.plugins.columns.close();
        self.features.plugins.block_actions();
        self.services.components.begin_shutdown();
        self.services.updater.begin_shutdown();
        self.block_terminal();
        self.features.cloud.block_configuration();
    }

    /// Keep every close request gated until mutations finish and their results are applied.
    pub(crate) fn check_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            // Other windows stay open: only this one goes, as in Explorer.
            // Not when quitting or restarting: those end every window.
            if !self.features.ops.quitting
                && !self.features.ops.confirm_quit
                && !self.restart_on_exit
                && self.hand_main_window_over(ctx)
            {
                return;
            }
            self.block_accepted_work(CloseStage::Request);
            self.save_session(true);
            if let Err(error) = self.save_linux_mounts() {
                self.notify(error);
            }
            let work = self.work_status();
            if self
                .features
                .ops
                .gate_close(work.close_work(), work.unsaved)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if work.readers_running() || self.features.cloud.mounts_running() {
                // Drives kept for the next launch still need releasing before the app exits.
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.quit_cancelling_jobs();
            }
        }
    }

    /// Closes the app, stopping transfers. Unfinished ones stay in `queue.json` for next time.
    pub(crate) fn quit_cancelling_jobs(&mut self) {
        self.block_accepted_work(CloseStage::Finish);
        self.persistence.retry();
        self.save_session(true);
        if self.persistence.explicit_failed() {
            self.features.ops.confirm_quit = true;
            self.notify("Closing paused because undo history or unfinished transfers couldn't be saved. Fix the problem shown and try again, or keep the app running.");
            return;
        }
        // Already reported when the save failed; closing loses only those latest changes.
        self.persistence.abandon_failed();
        if let Err(error) = self.save_linux_mounts() {
            self.features.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because Linux mount state couldn't be saved: {error}"
            ));
            return;
        }
        if !self.features.cloud.snapshot_recovery_applying()
            && let Err(error) = self.features.cloud.retry_persistence()
        {
            self.features.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because cloud connections couldn't be saved: {error}"
            ));
            return;
        }
        if let Err(error) = self.features.ops.begin_quit(
            |value| self.persistence.journal.save_confirmed(value),
            |value| self.persistence.queue.save_confirmed(value),
        ) {
            self.features.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because operation data couldn't be saved: {error}"
            ));
            return;
        }
        self.stop_instance_listener();
        self.features.ops.programs.shutdown();
        self.stop_terminal();
        self.features.archive.cancel_openings();
        self.features.storage.close_inventory();
        self.features.drive_health.cancel_reads();
        self.features.network.close_reads();
        if let Err(error) = self.services.shell.shutdown() {
            self.cancel_quit();
            self.notify(format!("Closing paused: {error}"));
            return;
        }
        self.finish_quit();
    }

    pub(crate) fn cancel_quit(&mut self) {
        self.features.ops.cancel_closing();
        self.features.ops.programs.keep_running();
        self.features.archive.keep_running();
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                if let Some(archive) = &mut tab.archive {
                    archive.keep_running();
                }
            }
        }
        self.features.props.keep_running();
        self.services.external_launches.keep_running();
        self.features.network.resume_connections();
        self.features.plugins.columns.keep_running();
        self.features.plugins.resume_actions();
        self.services.components.keep_running();
        self.services.updater.keep_running();
        self.resume_terminal();
        self.features.cloud.resume_configuration();
        if let Err(error) = self
            .features
            .plugins
            .resume_discovery(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.resume_network_reads();
        self.services.shell.keep_running();
        self.features.storage.resume_actions();
        if self.features.storage.resume_inventory() {
            self.load_storage();
        }
        if self.features.drive_health.resume_reads()
            && let Err(error) = self
                .features
                .drive_health
                .reload_native(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.resume_instance_listener();
        self.restart_on_exit = false;
    }

    pub(crate) fn finish_quit(&mut self) {
        if self.features.ops.quitting {
            self.save_session(true);
        }
        let work = self.work_status();
        let keep = self.preferences.settings.cloud_keep_connected;
        if self.features.ops.quitting && work.can_stop_mounts() {
            self.features.cloud.stop_mounts(keep);
        }
        // Stopping can settle a mount immediately; use its post-stop state.
        let finishing = work.accepted_running() || self.features.cloud.mounts_running();
        if self.features.ops.quitting && (work.operations || finishing) {
            // Releasing kept drives takes a moment and needs no screen.
            if work.operations
                || work.accepted_running()
                || self.features.cloud.mounts_block_close(keep)
            {
                self.features.ops.confirm_quit = true;
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        if self.features.ops.quitting
            && !work.operations
            && !finishing
            && work.persistence_pending()
        {
            self.features.ops.confirm_quit = true;
            return;
        }
        if !self.features.ops.quit_ready(finishing) {
            return;
        }
        self.services.index.shutdown();
        self.services.content.shutdown();
        let work = self.work_status();
        if work.readers_running() {
            self.features.ops.confirm_quit |= work.visible_readers();
            self.ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if work.unsaved {
            self.cancel_quit();
            self.notify("Closing paused because the file comparison still has unsaved changes.");
        } else {
            self.ctx
                .send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }
}
