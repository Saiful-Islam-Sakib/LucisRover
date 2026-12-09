//! Application-wide close admission, persistence and owned-work completion.

use super::App;
use eframe::egui;
use std::time::Duration;

mod view;
mod work;

#[derive(Clone, Copy)]
enum CloseStage {
    Request,
    Finish,
}

impl App {
    fn block_accepted_work(&mut self, stage: CloseStage) {
        self.ops.programs.block_new();
        self.archive.block_openings();
        self.props.block_edits();
        self.external_launches.block_new();
        self.shell.block_new();
        self.drive_health.block_new();
        self.storage.block_actions();
        if matches!(stage, CloseStage::Request) {
            self.network.close_reads();
        }
        self.network.block_connections();
        self.plugins.columns.close();
        self.plugins.block_actions();
        self.components.begin_shutdown();
        self.updater.begin_shutdown();
        self.block_terminal();
        self.cloud.block_configuration();
    }

    /// Keep every close request gated until mutations finish and their results are applied.
    pub(crate) fn check_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.block_accepted_work(CloseStage::Request);
            if let Err(error) = self.save_linux_mounts() {
                self.notify(error);
            }
            let work = self.work_status();
            if self.ops.gate_close(work.close_work(), work.unsaved) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if work.readers_running() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.quit_cancelling_jobs();
            }
        }
    }

    /// Closes the app, stopping transfers. Unfinished ones stay in `queue.json` for next time.
    pub(crate) fn quit_cancelling_jobs(&mut self) {
        self.block_accepted_work(CloseStage::Finish);
        if let Err(error) = self.save_linux_mounts() {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because Linux mount state couldn't be saved: {error}"
            ));
            return;
        }
        if !self.cloud.snapshot_recovery_applying()
            && let Err(error) = self.cloud.retry_persistence()
        {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because cloud connections couldn't be saved: {error}"
            ));
            return;
        }
        if let Err(error) = self.ops.begin_quit() {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because operation data couldn't be saved: {error}"
            ));
            return;
        }
        self.ops.programs.shutdown();
        self.stop_terminal();
        self.archive.cancel_openings();
        self.storage.close_inventory();
        self.drive_health.cancel_reads();
        self.network.close_reads();
        if let Err(error) = self.shell.shutdown() {
            self.cancel_quit();
            self.notify(format!("Closing paused: {error}"));
            return;
        }
        self.finish_quit();
    }

    pub(crate) fn cancel_quit(&mut self) {
        self.ops.cancel_closing();
        self.ops.programs.keep_running();
        self.archive.keep_running();
        self.props.keep_running();
        self.external_launches.keep_running();
        self.network.resume_connections();
        self.plugins.columns.keep_running();
        self.plugins.resume_actions();
        self.components.keep_running();
        self.updater.keep_running();
        self.resume_terminal();
        self.cloud.resume_configuration();
        if let Err(error) = self
            .plugins
            .resume_discovery(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.resume_network_reads();
        self.shell.keep_running();
        self.storage.resume_actions();
        if self.storage.resume_inventory() {
            self.load_storage();
        }
        if self.drive_health.resume_reads()
            && let Err(error) = self
                .drive_health
                .reload_native(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.restart_on_exit = false;
    }

    pub(crate) fn finish_quit(&mut self) {
        let work = self.work_status();
        if self.ops.quitting && work.can_stop_mounts() {
            self.cloud.stop_mounts();
        }
        // Stopping can settle a mount immediately; use its post-stop state.
        let finishing = work.accepted_running() || self.cloud.mounts_running();
        if self.ops.quitting && (work.operations || finishing) {
            self.ops.confirm_quit = true;
            return;
        }
        if self.ops.quitting && !work.operations && !finishing && work.persistence_pending() {
            self.ops.confirm_quit = true;
            return;
        }
        if !self.ops.quit_ready(finishing) {
            return;
        }
        self.index.shutdown();
        self.content.shutdown();
        let work = self.work_status();
        if work.readers_running() {
            self.ops.confirm_quit |= work.visible_readers();
            self.ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if work.unsaved {
            self.cancel_quit();
            self.notify("Closing paused because the file comparison still has unsaved changes.");
        } else {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
