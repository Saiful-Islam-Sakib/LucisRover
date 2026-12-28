//! Startup updates, restart/elevation and native window-title lifecycle.

use super::App;
use crate::{services::external_launch::Request, win};
use eframe::egui::{self, ViewportCommand};
use lucis_rover_core::path::display_path;

impl App {
    /// Opens this folder in a new elevated window, after the UAC prompt.
    /// Startup: tidy old versions, then look for an update unless the user checks by hand.
    pub(super) fn start_update_check(&mut self) {
        use crate::settings::UpdateCheck;
        if crate::update::layout().is_none() {
            return;
        }
        let request = (self.preferences.settings.update_check != UpdateCheck::Manual).then(|| {
            crate::update::Request {
                source: crate::update::Source::from_settings(&self.preferences.settings),
                install: self.preferences.settings.update_check == UpdateCheck::Auto,
                background: true,
            }
        });
        if let Err(error) = self
            .services
            .updater
            .startup(self.preferences.settings.keep_versions as usize, request)
        {
            self.notify(error);
        }
    }

    /// Closes this window and starts the current version (the launcher picks it).
    pub(crate) fn restart_app(&mut self) {
        self.restart_on_exit = true;
        // The whole app, whichever window asked (see `app/windows.rs`).
        self.ctx
            .send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
    }

    pub(super) fn run_as_admin(&mut self, s: usize) {
        if win::is_elevated() {
            self.notify("This window is already running as administrator.".to_owned());
            return;
        }
        let folder = self.current(s);
        self.launch_external(vec![Request::Elevated(folder)]);
    }

    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let tab = self.navigation.sides[self.navigation.active].tabs.active();
        let app = if win::is_elevated() {
            "Lucis Rover (Administrator)"
        } else {
            "Lucis Rover"
        };
        let title = match tab.path() {
            Some(p) if self.preferences.settings.full_path_title => {
                format!("{} — {app}", display_path(p))
            }
            Some(_) => format!("{} — {app}", tab.title()),
            None => app.to_owned(),
        };
        if title != self.presentation.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.presentation.title = title;
        }
    }
}
