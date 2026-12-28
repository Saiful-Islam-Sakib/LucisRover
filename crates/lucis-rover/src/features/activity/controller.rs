//! Activity bookkeeping each frame, and "Close when done".

use crate::app::App;
use crate::commands::Cmd;
use eframe::egui;

impl App {
    /// Records ended work and closes once nothing runs, if "Close when done" was chosen.
    pub(crate) fn update_activity(&mut self, ctx: &egui::Context) {
        let work = self.work_status();
        let labels = work.labels();
        self.features.activity.track(&work.user_labels());
        if self.features.activity.close_when_done
            && labels.is_empty()
            && !work.transfers
            && !work.accepted_running()
        {
            self.features.activity.close_when_done = false;
            if work.cloud_mounts || work.unsaved {
                // The close prompt still has a question; show the window for it.
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Minimized(false),
                );
            }
            // The app, not just the window this panel is drawn in.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    /// The close prompt's "Close when done": keep working, minimized, and close afterwards.
    pub(crate) fn close_when_done(&mut self, ctx: &egui::Context) {
        self.cancel_quit();
        self.features.activity.close_when_done = true;
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::Minimized(true),
        );
    }

    pub(crate) fn dispatch_activity(&mut self, _s: usize, _cmd: Cmd) {
        self.features.activity.open = !self.features.activity.open;
    }
}
