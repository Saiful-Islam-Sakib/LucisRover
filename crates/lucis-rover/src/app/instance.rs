//! The running window's side of single instance: later launches arrive here as new tabs.

use std::{io, path::PathBuf, sync::mpsc};

use eframe::egui;
use lucis_rover_platform::pipe::Server;

use super::App;
use crate::services::{instance, tasks};
use crate::settings::{Reopen, Startup};

pub(crate) struct Listener {
    task: tasks::Task<io::Result<()>>,
    launches: mpsc::Receiver<Option<PathBuf>>,
}

impl App {
    pub(super) fn start_instance_listener(&mut self, server: Option<Server>) {
        let Some(server) = server else {
            return;
        };
        let (tx, launches) = mpsc::channel();
        let cancel = tasks::CancelToken::default();
        let flag = cancel.clone();
        let ctx = self.ctx.clone();
        match tasks::spawn(
            "launch-hand-over",
            &crate::ui::repaint::wake(&self.ctx),
            cancel,
            move || {
                instance::listen(server, flag.flag(), |open| {
                    // The window may be closing; a lost launch is the only cost.
                    let _ = tx.send(open);
                    ctx.request_repaint();
                })
            },
        ) {
            Ok(task) => self.services.instance = Some(Listener { task, launches }),
            Err(error) => lucis_rover_services::log!(
                Warning,
                "Opening Lucis Rover again will open another window: {error}"
            ),
        }
    }

    /// Lets later launches open their own window: closing is now certain.
    pub(super) fn stop_instance_listener(&mut self) {
        self.services.instance = None;
    }

    /// Closing was cancelled: become the window later launches reach again.
    pub(super) fn resume_instance_listener(&mut self) {
        if self.services.instance.is_none() {
            self.start_instance_listener(instance::claim(&instance::pipe_name()));
        }
    }

    /// Where a launch without a folder opens, as at start (Settings › Startup › Open to).
    pub(crate) fn startup_folder(&self) -> PathBuf {
        let home = || {
            dirs::home_dir()
                .map(crate::win::long_path)
                .unwrap_or_else(|| PathBuf::from(r"C:\"))
        };
        match self.preferences.settings.startup {
            Startup::LastFolder => self.navigation.recent.first().cloned().unwrap_or_else(home),
            Startup::Home => home(),
            Startup::ThisPc => lucis_rover_core::path::this_pc(),
        }
    }

    pub(crate) fn poll_instance(&mut self) {
        let Some(listener) = &mut self.services.instance else {
            return;
        };
        let launches: Vec<_> = listener.launches.try_iter().collect();
        if let Some(outcome) = listener.task.try_take() {
            self.services.instance = None;
            let error = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(error.to_string()),
            };
            if let Some(error) = error {
                lucis_rover_services::log!(
                    Warning,
                    "Stopped taking launches; opening Lucis Rover again opens another window: {error}"
                );
            }
        }
        if launches.is_empty() {
            return;
        }
        let new_window = self.preferences.settings.reopen == Reopen::NewWindow;
        for open in launches {
            let path = open.unwrap_or_else(|| self.startup_folder());
            if new_window {
                self.open_window(path);
            } else {
                let side = self.navigation.active;
                self.open_tab(side, path, true);
            }
        }
        if !new_window {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }
}
