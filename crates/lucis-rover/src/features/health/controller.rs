use super::view::{self, Action};
use crate::app::App;
use lucis_rover_storage::{Disk, helper::DiskRef};

impl App {
    pub(crate) fn open_drive_health(&mut self, disk: Disk, title: String) {
        let target = DiskRef {
            number: disk.number,
            size: disk.size,
            device_id: disk.device_id.clone(),
        };
        if let Err(error) =
            self.features
                .drive_health
                .open(target, title, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn read_admin_health(&mut self) {
        if let Err(error) = self
            .features
            .drive_health
            .read_administrator(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(crate) fn poll_drive_health(&mut self) -> Vec<String> {
        let mut update = self.features.drive_health.poll();
        if update.administrator_failed
            && (self.features.ops.quitting || self.features.ops.confirm_quit)
        {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because an administrator health read failed. Inspect its outcome before closing."
                    .into(),
            );
        }
        update.notices
    }
    pub(crate) fn drive_health_window(&mut self, ctx: &egui::Context) {
        match view::show(ctx, &self.features.drive_health) {
            Some(Action::Close) => self.features.drive_health.close_window(),
            Some(Action::Refresh) => {
                if let Err(error) = self
                    .features
                    .drive_health
                    .refresh(&crate::ui::repaint::wake(ctx))
                {
                    self.notify(error);
                }
            }
            Some(Action::ReadMore) => self.read_admin_health(),
            None => {}
        }
    }
}
