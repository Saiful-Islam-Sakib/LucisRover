//! Application integration for bounded feature rendering and outcomes.

use super::{state::*, view};
use crate::app::App;

impl App {
    /// Draws the disk-management dialog. Returns `true` while it stays open.
    pub(crate) fn disk_op_dialog(&mut self, ctx: &egui::Context, op: &mut DiskOp) -> bool {
        let outcome = view::show(ctx, op, self.features.storage.actions_running());
        if outcome.go {
            match request(op) {
                Ok(action) => match self.start_storage_helper(action) {
                    Ok(()) => {
                        self.notify(format!("{}…", outcome.title));
                        return false;
                    }
                    Err(error) => op.error = Some(error),
                },
                Err(e) => op.error = Some(e),
            }
        }
        outcome.open
    }
}
