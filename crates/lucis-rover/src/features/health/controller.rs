use crate::app::App;

impl App {
    pub(crate) fn open_drive_health(&mut self, disk: u32, title: String) {
        if let Err(error) =
            self.drive_health
                .open(disk, title, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn read_admin_health(&mut self) {
        if let Err(error) = self
            .drive_health
            .read_administrator(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(crate) fn poll_drive_health(&mut self) -> Vec<String> {
        let mut update = self.drive_health.poll();
        if update.administrator_failed && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because an administrator health read failed. Inspect its outcome before closing."
                    .into(),
            );
        }
        update.notices
    }
}
