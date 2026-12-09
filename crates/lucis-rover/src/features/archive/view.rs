//! Read-only archive browser (ZIP, 7z, tar.*, .gz/.xz/.bz2). The archive is read once on a worker
//! thread; moving between folders inside it is then instant.

use std::path::PathBuf;

use eframe::egui::{self, RichText};

use crate::{app::App, archive::ArchiveEntry, ui::repaint::wake};

pub(crate) use super::state::ArchiveState;

enum Action {
    Enter(String),
    Up,
    Open(String),
    ExtractAll,
}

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
        if self.features.network.connections_running()
            || self.features.plugins.actions_running()
            || self.services.components.installing()
            || self.features.cloud.configuration_running()
        {
            self.notify(
                "Wait for network/cloud requests, plugin actions and component installations to finish before opening an archive file.",
            );
            return;
        }
        if let Err(error) = self.features.archive.open_file(name, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn archive_window(&mut self, ctx: &egui::Context) {
        if !self.features.archive.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        let kind = self
            .features
            .archive
            .path
            .as_deref()
            .and_then(crate::archive::format)
            .map_or("archive", |f| f.label());
        egui::Window::new(format!("Browse {kind} archive"))
            .id(egui::Id::unique("archive-browser"))
            .open(&mut open)
            .default_size([760.0, 620.0])
            .resizable(true)
            .show(ctx, |ui| {
                if let Some(path) = &self.features.archive.path {
                    ui.label(RichText::new(path.display().to_string()).strong());
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.features.archive.prefix.is_empty(),
                            egui::Button::new("Up"),
                        )
                        .clicked()
                    {
                        action = Some(Action::Up);
                    }
                    ui.label(if self.features.archive.prefix.is_empty() {
                        "/".to_owned()
                    } else {
                        format!("/{}", self.features.archive.prefix)
                    });
                    if self.features.archive.loading() {
                        ui.spinner();
                        ui.label("Reading archive…");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.features.archive.loading(),
                                egui::Button::new("Extract all"),
                            )
                            .on_hover_text("Extract into a new folder next to the archive")
                            .clicked()
                        {
                            action = Some(Action::ExtractAll);
                        }
                    });
                });
                if let Some(error) = &self.features.archive.error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let (Some(listing), Some(catalog)) = (
                    &self.features.archive.listing,
                    &self.features.archive.catalog,
                ) {
                    let mut notes = Vec::new();
                    if catalog.skipped > 0 {
                        notes.push(format!(
                            "{} unsafe path(s) or link(s) skipped",
                            catalog.skipped
                        ));
                    }
                    if catalog.truncated {
                        notes.push("archive too large; only the first 200,000 entries".into());
                    }
                    if listing.truncated {
                        notes.push("folder capped at 10,000 items".into());
                    }
                    let mut summary = format!("{} item(s)", listing.entries.len());
                    for n in notes {
                        summary.push_str(" · ");
                        summary.push_str(&n);
                    }
                    ui.label(summary);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for entry in &listing.entries {
                            archive_row(ui, entry, &self.features.archive.prefix, &mut action);
                        }
                    });
                }
                ui.separator();
                ui.label(
                    RichText::new(
                        "Double-click a file to open a temporary copy. The archive isn't modified.",
                    )
                    .small()
                    .weak(),
                );
            });
        if !open {
            self.features.archive.close();
        }
        match action {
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

fn archive_row(ui: &mut egui::Ui, entry: &ArchiveEntry, prefix: &str, action: &mut Option<Action>) {
    ui.horizontal(|ui| {
        let icon = if entry.is_dir { "📁" } else { "📄" };
        let r = ui.add(egui::Button::new(format!("{icon} {}", entry.name)).frame(false));
        if entry.is_dir {
            if r.clicked() {
                action.replace(Action::Enter(entry.name.clone()));
            }
        } else if r.double_clicked() {
            action.replace(Action::Open(format!("{prefix}{}", entry.name)));
        }
        if let Some(size) = entry.size {
            ui.label(RichText::new(lucis_rover_core::format::format_size(size)).weak());
        }
    });
}
