//! Read-only archive browser (ZIP, 7z, tar.*, .gz/.xz/.bz2). The archive is read once on a worker
//! thread; moving between folders inside it is then instant.

use std::{path::PathBuf, sync::Arc, thread};

use eframe::egui::{self, RichText};

use crate::{
    app::{App, Msg},
    archive::{ArchiveEntry, ArchiveListing, Catalog},
};

#[derive(Default)]
pub(crate) struct ArchiveState {
    pub open: bool,
    request_id: u64,
    pub path: Option<PathBuf>,
    prefix: String,
    loading: bool,
    catalog: Option<Arc<Catalog>>,
    listing: Option<ArchiveListing>,
    error: Option<String>,
}

enum Action {
    Enter(String),
    Up,
    Open(String),
    ExtractAll,
}

impl App {
    pub(crate) fn open_archive(&mut self, path: PathBuf) {
        self.archive.open = true;
        self.archive.path = Some(path.clone());
        self.archive.prefix.clear();
        self.archive.request_id = self.archive.request_id.wrapping_add(1);
        let request_id = self.archive.request_id;
        self.archive.loading = true;
        self.archive.catalog = None;
        self.archive.listing = None;
        self.archive.error = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = crate::archive::catalog(&path, crate::archive::BROWSE_LIMIT, &|| true)
                .map(Arc::new);
            if tx.send(Msg::ArchiveLoaded(request_id, result)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn archive_loaded(&mut self, request_id: u64, result: Result<Arc<Catalog>, String>) {
        if request_id != self.archive.request_id {
            return;
        }
        self.archive.loading = false;
        match result {
            Ok(catalog) => {
                self.archive.catalog = Some(catalog);
                self.archive.error = None;
                self.refresh_archive_listing();
            }
            Err(error) => {
                self.archive.catalog = None;
                self.archive.listing = None;
                self.archive.error = Some(error);
            }
        }
    }

    fn refresh_archive_listing(&mut self) {
        self.archive.listing = self
            .archive
            .catalog
            .as_ref()
            .map(|c| crate::archive::children(c, &self.archive.prefix));
    }

    /// Extracts one file to a temp folder and opens it with its default app.
    fn open_archive_file(&mut self, name: String) {
        let Some(archive) = self.archive.path.clone() else {
            return;
        };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let dir = crate::archive::temp_dir_for(&archive);
            let result = crate::archive::extract_one(&archive, &name, &dir)
                .and_then(|f| crate::win::shell_open(&f));
            if let Err(e) = result {
                let _ = tx.send(Msg::Notice(e));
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
        let kind = self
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
                        ui.label("Reading archive…");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.archive.loading, egui::Button::new("Extract all"))
                            .on_hover_text("Extract into a new folder next to the archive")
                            .clicked()
                        {
                            action = Some(Action::ExtractAll);
                        }
                    });
                });
                if let Some(error) = &self.archive.error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let (Some(listing), Some(catalog)) =
                    (&self.archive.listing, &self.archive.catalog)
                {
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
                            archive_row(ui, entry, &self.archive.prefix, &mut action);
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
            self.archive.open = false;
            self.archive.catalog = None;
            self.archive.listing = None;
        }
        match action {
            Some(Action::Enter(name)) => {
                self.archive.prefix.push_str(&name);
                self.archive.prefix.push('/');
                self.refresh_archive_listing();
            }
            Some(Action::Up) => {
                self.archive.prefix = self
                    .archive
                    .prefix
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .map_or_else(String::new, |(parent, _)| format!("{parent}/"));
                self.refresh_archive_listing();
            }
            Some(Action::Open(name)) => self.open_archive_file(name),
            Some(Action::ExtractAll) => {
                if let Some(archive) = self.archive.path.clone() {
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
