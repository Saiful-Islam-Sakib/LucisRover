//! Application integration for the feature's bounded state and view outcomes.

use super::view::{self, Action};
use crate::{app::App, ui::repaint::wake};
use std::path::PathBuf;

impl App {
    pub(crate) fn open_archive(&mut self, path: PathBuf) {
        if let Err(error) = self.features.archive.request(path, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_archive_workers(&mut self) {
        let notices = self.features.archive.poll();
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }

    /// Extracts one file to a temp folder and opens it with its default app.
    fn open_archive_file(&mut self, name: String) {
        if let Some(reason) = self.mutation_reason(crate::app::Mutation::ArchiveOpen) {
            self.notify(reason);
            return;
        }
        if let Err(error) = self.features.archive.open_file(name, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn archive_window(&mut self, ctx: &egui::Context) {
        let outcome = view::show(ctx, &self.features.archive);
        if outcome.close {
            self.features.archive.close();
        }
        match outcome.action {
            Some(Action::Enter(name)) => {
                self.features.archive.enter(&name);
            }
            Some(Action::Up) => {
                self.features.archive.up();
            }
            Some(Action::Open(name)) => self.open_archive_file(name),
            Some(Action::ExtractAll) => {
                if let Some(archive) = self.features.archive.path.clone() {
                    self.spawn_zip(crate::jobs::What::Extract {
                        archive,
                        dest: None,
                    });
                }
            }
            None => {}
        }
    }
}
