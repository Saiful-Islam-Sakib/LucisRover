//! Read-only ZIP archive browser.

use std::{path::PathBuf, thread};

use eframe::egui::{self, RichText};

use crate::{
    app::{App, Msg},
    archive::{ArchiveEntry, ArchiveListing},
};

#[derive(Default)]
pub(crate) struct ArchiveState {
    pub open: bool,
    request_id: u64,
    pub path: Option<PathBuf>,
    prefix: String,
    loading: bool,
    listing: Option<ArchiveListing>,
    error: Option<String>,
}

enum Action {
    Enter(String),
    Up,
}

impl App {
    pub(crate) fn open_archive(&mut self, path: PathBuf) {
        self.archive.open = true;
        self.archive.path = Some(path);
        self.archive.prefix.clear();
        self.load_archive_listing();
    }

    pub(crate) fn archive_loaded(
        &mut self,
        request_id: u64,
        result: Result<ArchiveListing, String>,
    ) {
        if request_id != self.archive.request_id {
            return;
        }
        self.archive.loading = false;
        match result {
            Ok(listing) => {
                self.archive.listing = Some(listing);
                self.archive.error = None;
            }
            Err(error) => {
                self.archive.listing = None;
                self.archive.error = Some(error);
            }
        }
    }

    fn load_archive_listing(&mut self) {
        let Some(path) = self.archive.path.clone() else {
            return;
        };
        self.archive.request_id = self.archive.request_id.wrapping_add(1);
        let request_id = self.archive.request_id;
        let prefix = self.archive.prefix.clone();
        self.archive.loading = true;
        self.archive.listing = None;
        self.archive.error = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = crate::archive::list(path, prefix);
            if tx.send(Msg::ArchiveLoaded(request_id, result)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn archive_window(&mut self, ctx: &egui::Context) {
        if !self.archive.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        egui::Window::new("Browse ZIP archive")
            .open(&mut open)
            .default_size([760.0, 620.0])
            .resizable(true)
            .show(ctx, |ui| {
                if let Some(path) = &self.archive.path {
                    ui.label(RichText::new(path.display().to_string()).strong());
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.archive.prefix.is_empty(), egui::Button::new("Up"))
                        .clicked()
                    {
                        action = Some(Action::Up);
                    }
                    ui.label(if self.archive.prefix.is_empty() {
                        "/".to_owned()
                    } else {
                        format!("/{}", self.archive.prefix)
                    });
                    if self.archive.loading {
                        ui.spinner();
                    }
                });
                if let Some(error) = &self.archive.error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let Some(listing) = &self.archive.listing {
                    ui.label(format!(
                        "{} item(s){}{}",
                        listing.entries.len(),
                        if listing.skipped_unsafe > 0 {
                            format!(" · {} unsafe path(s) skipped", listing.skipped_unsafe)
                        } else {
                            String::new()
                        },
                        if listing.truncated {
                            " · listing capped at 10,000 items"
                        } else {
                            ""
                        }
                    ));
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for entry in &listing.entries {
                            archive_row(ui, entry, &mut action);
                        }
                    });
                }
                ui.separator();
                ui.label(
                    RichText::new("Read-only browsing. No files are extracted or modified.")
                        .small()
                        .weak(),
                );
            });
        if !open {
            self.archive.open = false;
        }
        if let Some(action) = action {
            match action {
                Action::Enter(name) => {
                    if !self.archive.prefix.is_empty() {
                        self.archive.prefix.push('/');
                    }
                    self.archive.prefix.push_str(&name);
                    self.archive.prefix.push('/');
                    self.load_archive_listing();
                }
                Action::Up => {
                    self.archive.prefix = self
                        .archive
                        .prefix
                        .trim_end_matches('/')
                        .rsplit_once('/')
                        .map_or_else(String::new, |(parent, _)| format!("{parent}/"));
                    self.load_archive_listing();
                }
            }
        }
    }
}

fn archive_row(ui: &mut egui::Ui, entry: &ArchiveEntry, action: &mut Option<Action>) {
    ui.horizontal(|ui| {
        let icon = if entry.is_dir { "📁" } else { "📄" };
        if ui.button(format!("{icon} {}", entry.name)).clicked() && entry.is_dir {
            action.replace(Action::Enter(entry.name.clone()));
        }
        if let Some(size) = entry.size {
            ui.label(lucis_rover_core::format::format_size(size));
        }
    });
}
