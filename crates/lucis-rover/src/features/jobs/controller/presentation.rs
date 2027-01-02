//! Application routing for bounded operation views; mutation ownership stays in the controller.

use super::super::{
    state::{Phase, TOAST_TIME},
    view::{self, ProgramsAction, SavedAction, ToastAction},
};
use crate::app::App;
use egui::Ui;
use lucis_rover_ops::{exec::ErrorChoice, journal::Direction};

impl App {
    // ---- transfer panel -------------------------------------------------------------

    pub(crate) fn transfers_panel(&mut self, ui: &mut Ui) {
        view::history_notice(ui, self.features.ops.history_notice());
        self.saved_transfers(ui);
        if view::program_banner(ui, &self.features.ops.programs)
            && let Err(error) = self.features.ops.programs.reopen()
        {
            self.notify(error);
        }
        let queued = self.features.ops.queued();
        if let Some(held) = view::queue_header(ui, &self.features.ops, queued) {
            self.set_queue_held(held);
        }
        let view::PanelOutcome {
            cancel,
            force,
            reorder,
        } = view::job_rows(ui, &self.features.ops, queued);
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
        match view::saved_transfers(ui, &self.features.ops) {
            Some(SavedAction::Resume) => self.resume_saved(),
            Some(SavedAction::Discard(which)) => self.discard_saved(which),
            None => {}
        }
    }

    // ---- dialogs --------------------------------------------------------------------

    pub(crate) fn ops_dialogs(&mut self, ctx: &egui::Context) {
        self.features.ops.show_next_delete_confirmation();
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
        let choice = view::delete_dialog(ctx, c, &self.services.icons);
        match choice {
            Some(true) => self.delete_confirmed(),
            Some(false) => {
                self.features.ops.confirm = None;
                self.features.ops.show_next_delete_confirmation();
            }
            None => {}
        }
    }

    fn review_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let id = job.id;
        let choice = view::review_dialog(ctx, job);
        match choice {
            Some(true) => self.approve_job(id),
            Some(false) => self.drop_job(id),
            None => {}
        }
    }

    fn conflict_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let view::ConflictOutcome { cancel, choice } = view::conflict_dialog(ctx, job);
        if cancel {
            job.cancel();
        } else if let Some(res) = choice
            && let Some((_, reply)) = job.conflict.take()
        {
            let _ = reply.send((res, job.apply_all));
        }
    }

    fn programs_dialog(&mut self, ctx: &egui::Context) {
        let request = self.features.ops.programs.request().cloned();
        let guard = self
            .features
            .cloud
            .ensure_programs_can_close(self.features.ops.programs.process_ids())
            .err();

        let choice = view::programs_dialog(
            ctx,
            &self.features.ops.programs,
            request.as_ref(),
            guard.as_deref(),
        );
        match choice {
            Some(ProgramsAction::Review) => {
                if let Some(request) = request {
                    self.review_programs(request);
                } else {
                    self.notify("The original program request is unavailable.");
                }
            }
            Some(ProgramsAction::Close(force)) => self.confirm_programs(force),
            Some(ProgramsAction::Back) => {
                if let Err(error) = self.features.ops.programs.dismiss() {
                    self.notify(error);
                }
            }
            None => {}
        }
    }

    fn error_dialog(&mut self, ctx: &egui::Context, i: usize) {
        let job = &mut self.features.ops.jobs[i];
        let view::ErrorOutcome { choice, review } = view::error_dialog(ctx, job);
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

        let block_reason = self.features.ops.history_block_reason().or_else(|| {
            self.features
                .ops
                .journal
                .get(t.undo?)
                .and_then(|entry| entry.replay_block_reason(Direction::Undo))
        });
        match view::toast(ctx, t, block_reason) {
            Some(ToastAction::Undo(id)) => self.undo_entry(id),
            Some(ToastAction::Close) => self.features.ops.toast = None,
            None => {}
        }
    }
}
