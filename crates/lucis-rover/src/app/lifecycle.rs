//! Startup updates, restart/elevation and native window-title lifecycle.

use super::{App, Msg};
use crate::win;
use eframe::egui::{self, ViewportCommand};
use lucis_rover_core::path::display_path;
use std::thread;

impl App {
    /// Opens this folder in a new elevated window, after the UAC prompt.
    /// Startup: tidy old versions, then look for an update unless the user checks by hand.
    pub(super) fn start_update_check(&mut self) {
        use crate::settings::UpdateCheck;
        if crate::update::layout().is_none() {
            return;
        }
        crate::update::housekeeping(self.settings.keep_versions as usize);
        if self.settings.update_check != UpdateCheck::Manual {
            self.updater.check(
                crate::update::Source::from_settings(&self.settings),
                self.settings.update_check == UpdateCheck::Auto,
                true,
            );
        }
    }

    /// Closes this window and starts the current version (the launcher picks it).
    pub(crate) fn restart_app(&mut self) {
        self.restart_on_exit = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub(super) fn run_as_admin(&mut self, s: usize) {
        if win::is_elevated() {
            self.notify("This window is already running as administrator.".to_owned());
            return;
        }
        let folder = self.current(s);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            if let Err(e) = win::relaunch_elevated(folder.as_deref()) {
                let _ = tx.send(Msg::Notice(e));
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let tab = self.sides[self.active].tabs.active();
        let app = if win::is_elevated() {
            "Lucis Rover File Manager (Administrator)"
        } else {
            "Lucis Rover File Manager"
        };
        let title = match tab.path() {
            Some(p) if self.settings.full_path_title => format!("{} — {app}", display_path(p)),
            Some(_) => format!("{} — {app}", tab.title()),
            None => app.to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}
