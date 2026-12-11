//! Application integration for the feature's bounded state and view outcomes.

use super::view::{self, Action};
use crate::{app::App, commands::Cmd, ui::repaint::wake};
use lucis_rover_core::provider::ArchiveLocation;
use std::path::PathBuf;

impl App {
    pub(crate) fn open_archive_tab(
        &mut self,
        side: usize,
        location: ArchiveLocation,
        active: bool,
    ) {
        let tab = self.make_archive_tab(location);
        self.navigation.sides[side]
            .tabs
            .insert_after_active(tab, active);
        self.navigation.sides[side].address = None;
        self.navigation.sides[side].rename = None;
    }

    pub(crate) fn archive_tab_view(&mut self, ui: &mut egui::Ui, side: usize) {
        let tab = self.navigation.sides[side].tabs.active_mut();
        let action = tab.archive.as_mut().and_then(|archive| {
            let action = ui
                .push_id(("archive-tab", tab.id), |ui| {
                    view::contents(ui, archive, true)
                })
                .inner;
            archive.scroll_to_selected = false;
            action
        });
        if let Some(action) = action {
            self.archive_tab_action(side, action);
        }
    }

    fn archive_tab_action(&mut self, side: usize, action: Action) {
        let wake = wake(&self.ctx);
        let Some(archive) = self.navigation.sides[side]
            .tabs
            .active_mut()
            .archive
            .as_mut()
        else {
            self.notify("The archive tab is no longer open.");
            return;
        };
        match action {
            Action::Open(name) => {
                let path = archive.path().map(std::path::Path::to_path_buf);
                if let Some(reason) = self.mutation_reason(crate::app::Mutation::ArchiveOpen) {
                    self.notify(reason);
                    return;
                }
                if let Some(path) = path
                    && let Err(error) = self.features.archive.open_file_at(path, name, &wake)
                {
                    self.notify(error);
                }
            }
            Action::Up => {
                if archive
                    .location()
                    .is_some_and(|location| location.member().is_empty())
                {
                    let parent = archive
                        .path()
                        .and_then(std::path::Path::parent)
                        .filter(|path| !path.as_os_str().is_empty())
                        .map_or_else(
                            lucis_rover_core::path::this_pc,
                            std::path::Path::to_path_buf,
                        );
                    self.navigate(side, parent);
                } else {
                    archive.up();
                }
            }
            Action::Enter(name) => {
                archive.enter(&name);
            }
            Action::Select(index) => {
                archive.select(index);
            }
            Action::Refresh => {
                if let Err(error) = archive.refresh(&wake) {
                    self.notify(error);
                }
            }
            Action::ExtractAll => self.notify(
                "Archive tabs are read-only. Extract from the archive's containing folder.",
            ),
        }
    }

    pub(crate) fn archive_tab_navigation(&mut self, side: usize, cmd: Cmd) -> bool {
        let Some(archive) = self.navigation.sides[side]
            .tabs
            .active_mut()
            .archive
            .as_mut()
        else {
            return false;
        };
        match cmd {
            Cmd::Back => archive.back(),
            Cmd::Forward => archive.forward(),
            Cmd::Up => self.archive_tab_action(side, Action::Up),
            Cmd::Refresh => self.archive_tab_action(side, Action::Refresh),
            _ => return false,
        }
        true
    }

    pub(crate) fn archive_tab_keys(&mut self, ctx: &egui::Context, side: usize) -> bool {
        let Some(archive) = self.navigation.sides[side]
            .tabs
            .active_mut()
            .archive
            .as_mut()
        else {
            return false;
        };
        let mut action = None;
        ctx.input_mut(|input| {
            if input.modifiers.any() {
                return;
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                archive.move_selection(1);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                archive.move_selection(-1);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                archive.select(0);
                archive.scroll_to_selected = true;
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                archive.select(usize::MAX);
                archive.scroll_to_selected = true;
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::PageDown) {
                archive.move_selection(15);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::PageUp) {
                archive.move_selection(-15);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Backspace) {
                action = Some(Action::Up);
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                action = archive.selected_entry().map(|entry| {
                    if entry.is_dir {
                        Action::Enter(entry.name.clone())
                    } else {
                        Action::Open(format!("{}{}", archive.prefix(), entry.name))
                    }
                });
            }
        });
        if let Some(action) = action {
            self.archive_tab_action(side, action);
        }
        true
    }

    pub(crate) fn open_archive(&mut self, path: PathBuf) {
        if let Err(error) = self.features.archive.request(path, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_archive_workers(&mut self) {
        self.features.archive.start_deferred(&wake(&self.ctx));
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
                if let Some(archive) = self
                    .features
                    .archive
                    .path()
                    .map(std::path::Path::to_path_buf)
                {
                    self.spawn_zip(crate::jobs::What::Extract {
                        archive,
                        dest: None,
                    });
                }
            }
            Some(Action::Select(index)) => self.features.archive.select(index),
            Some(Action::Refresh) => {
                if let Err(error) = self.features.archive.refresh(&wake(&self.ctx)) {
                    self.notify(error);
                }
            }
            None => {}
        }
    }
}
