//! Application integration: the page, its refreshes, and restore and delete jobs.

use super::{
    state::{Confirm, delete_steps, restore_steps},
    view::{self, Act},
};
use crate::{app::App, jobs::What, theme::Theme, ui::repaint::wake};
use eframe::egui::{self, Ui};
use lucis_rover_ops::exec::Policy;

impl App {
    pub(crate) fn recycle_bin_page(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let running = self.features.ops.jobs_running();
        let bin = &mut self.features.recycle_bin;
        if let Some(error) = bin.poll() {
            self.notify(error);
        }
        let bin = &mut self.features.recycle_bin;
        // List on first visit, and again when operations (restore, delete, undo) finish.
        let finished = bin.jobs_seen && !running;
        bin.jobs_seen = running;
        if (!bin.loaded || finished) && !bin.is_loading() {
            self.refresh_recycle_bin();
        }
        let filter = self.pane(s).filter().to_lowercase();
        let act = view::page(ui, &self.features.recycle_bin, t, &filter);
        let bin = &mut self.features.recycle_bin;
        match act {
            Some(Act::Refresh) => self.refresh_recycle_bin(),
            Some(Act::SelectAll) => bin.select_all(),
            Some(Act::Click(i, ctrl, shift)) => bin.click(i, ctrl, shift),
            Some(Act::Only(i)) => bin.click(i, false, false),
            Some(Act::Restore(infos)) => self.restore_from_bin(&infos),
            Some(Act::AskDelete(infos)) if !infos.is_empty() => {
                bin.confirm = Some(Confirm::Delete(infos));
            }
            Some(Act::AskEmpty) => bin.confirm = Some(Confirm::Empty),
            Some(Act::AskDelete(_)) | None => {}
        }
    }

    pub(crate) fn refresh_recycle_bin(&mut self) {
        let wake = wake(&self.ctx);
        if let Some(error) = self.features.recycle_bin.refresh(&wake) {
            self.notify(error);
        }
    }

    fn restore_from_bin(&mut self, infos: &[std::path::PathBuf]) {
        let items = self.features.recycle_bin.pick(infos);
        if items.is_empty() {
            return;
        }
        let originals = items.iter().map(|item| item.original.clone()).collect();
        self.start_steps(
            What::Restore(originals),
            restore_steps(&items),
            Policy::Skip,
        );
    }

    /// The permanent-delete and empty confirmations.
    pub(crate) fn recycle_bin_dialogs(&mut self, ctx: &egui::Context) {
        let Some(confirm) = self.features.recycle_bin.confirm.clone() else {
            return;
        };
        let Some(go) = view::confirm_dialog(ctx, &confirm, &self.features.recycle_bin) else {
            return;
        };
        self.features.recycle_bin.confirm = None;
        if !go {
            return;
        }
        let bin = &self.features.recycle_bin;
        let items = match &confirm {
            Confirm::Delete(infos) => bin.pick(infos),
            Confirm::Empty => bin.items.clone(),
        };
        if items.is_empty() {
            return;
        }
        let originals = items.iter().map(|item| item.original.clone()).collect();
        self.start_steps(What::Delete(originals), delete_steps(&items), Policy::Skip);
    }
}
