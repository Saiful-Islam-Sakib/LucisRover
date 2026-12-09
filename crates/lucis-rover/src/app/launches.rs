//! Accepted external actions and their normal-shutdown outcomes.

use super::App;
use crate::services::external_launch::Request;

impl App {
    pub(crate) fn launch_external(&mut self, requests: Vec<Request>) {
        if let Err(error) = self
            .services
            .external_launches
            .submit(requests, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn poll_external_launches(&mut self) -> Vec<String> {
        let mut update = self.services.external_launches.poll();
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because an external launch failed. Inspect its outcome before retrying or closing."
                    .into(),
            );
        }
        update.notices
    }
}
