//! Search window, asynchronous execution, and result navigation.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

use crate::{
    app::{App, Msg},
    search::{SearchReport, SearchRequest, SearchResult},
};

#[derive(Default)]
pub(crate) struct SearchState {
    pub open: bool,
    root: String,
    name_pattern: String,
    content_pattern: String,
    regex: bool,
    include_hidden: bool,
    running: bool,
    cancel: Option<Arc<AtomicBool>>,
    report: Option<SearchReport>,
    error: Option<String>,
    saved: Vec<SavedSearch>,
    pub quick: crate::quick_ui::QuickSearch,
    /// Showing the file-contents search instead of the instant name search.
    contents: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedSearch {
    label: String,
    root: String,
    name_pattern: String,
    content_pattern: String,
    regex: bool,
    include_hidden: bool,
}

enum Action {
    Start,
    Cancel,
    Save,
    Load(SavedSearch),
    Open(PathBuf, bool),
}

impl App {
    pub(crate) fn restore_saved_searches(&mut self) -> Result<(), String> {
        let Some(contents) = crate::session::Session::read_config("saved-searches.json") else {
            return Ok(());
        };
        self.search.saved = serde_json::from_str(&contents)
            .map_err(|error| format!("Couldn't read saved searches: {error}"))?;
        Ok(())
    }

    fn save_current_search(&mut self) {
        if self.search.name_pattern.trim().is_empty()
            && self.search.content_pattern.trim().is_empty()
        {
            self.search.error = Some("Enter a query before saving this search.".into());
            return;
        }
        let query = if self.search.name_pattern.trim().is_empty() {
            self.search.content_pattern.trim().to_owned()
        } else {
            self.search.name_pattern.trim().to_owned()
        };
        let root_name = PathBuf::from(self.search.root.trim())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.search.root.clone());
        let saved = SavedSearch {
            label: format!("{query} · {root_name}"),
            root: self.search.root.clone(),
            name_pattern: self.search.name_pattern.clone(),
            content_pattern: self.search.content_pattern.clone(),
            regex: self.search.regex,
            include_hidden: self.search.include_hidden,
        };
        self.search.saved.retain(|entry| {
            entry.root != saved.root
                || entry.name_pattern != saved.name_pattern
                || entry.content_pattern != saved.content_pattern
                || entry.regex != saved.regex
                || entry.include_hidden != saved.include_hidden
        });
        self.search.saved.push(saved);
        if self.search.saved.len() > 50 {
            self.search.saved.remove(0);
        }
        match serde_json::to_string_pretty(&self.search.saved)
            .map_err(|error| format!("Couldn't serialize saved searches: {error}"))
            .and_then(|json| {
                crate::session::Session::write_config("saved-searches.json", &json)
                    .map_err(|error| format!("Couldn't save searches: {error}"))
            }) {
            Ok(()) => self.search.error = None,
            Err(error) => self.search.error = Some(error),
        }
    }

    fn apply_saved_search(&mut self, saved: SavedSearch) {
        self.search.root = saved.root;
        self.search.name_pattern = saved.name_pattern;
        self.search.content_pattern = saved.content_pattern;
        self.search.regex = saved.regex;
        self.search.include_hidden = saved.include_hidden;
        self.search.error = None;
    }

    pub(crate) fn open_search(&mut self) {
        if self.search.root.is_empty() {
            self.search.root = self
                .current(self.active)
                .or_else(dirs::home_dir)
                .map(|path| crate::win::long_path(path).to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        self.search.quick.set_folder(self.current(self.active));
        self.search.quick.focus = true;
        self.search.open = true;
    }

    pub(crate) fn search_completed(&mut self, report: SearchReport) {
        self.search.running = false;
        self.search.cancel = None;
        self.search.report = Some(report);
    }

    pub(crate) fn search_window(&mut self, ctx: &egui::Context) {
        if !self.search.open {
            return;
        }
        let mut actions = Vec::new();
        let mut open = true;
        let indexed = self.index.shared().is_some();
        egui::Window::new("Search")
            .open(&mut open)
            .default_size([920.0, 640.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(!self.search.contents, "File names").clicked() {
                        self.search.contents = false;
                        self.search.quick.focus = true;
                    }
                    if ui.selectable_label(self.search.contents, "File contents").clicked() {
                        self.search.contents = true;
                    }
                });
                ui.add_space(4.0);
                if !self.search.contents {
                    if indexed {
                        self.quick_search_ui(ui);
                    } else {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            ui.label("Instant name search is off.");
                            if ui.button("Turn on the file name index").clicked() {
                                self.settings.index_enabled = true;
                                self.search.quick.focus = true;
                            }
                            ui.label(
                                RichText::new(
                                    "Indexes all fixed drives in the background; uses about 60 MB per million files.",
                                )
                                .small()
                                .weak(),
                            );
                        });
                    }
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.add_enabled(
                        !self.search.running,
                        egui::TextEdit::singleline(&mut self.search.root)
                            .desired_width(ui.available_width()),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Name pattern");
                    ui.add_enabled(
                        !self.search.running,
                        egui::TextEdit::singleline(&mut self.search.name_pattern)
                            .hint_text("*.rs"),
                    );
                    ui.add_enabled(
                        !self.search.running,
                        egui::Checkbox::new(&mut self.search.include_hidden, "Include hidden"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("File contents");
                    ui.add_enabled(
                        !self.search.running,
                        egui::TextEdit::singleline(&mut self.search.content_pattern)
                            .desired_width(280.0)
                            .hint_text("text or regular expression"),
                    );
                    ui.add_enabled(
                        !self.search.running,
                        egui::Checkbox::new(&mut self.search.regex, "Regex"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!self.search.running, |ui| {
                        if !self.search.saved.is_empty() {
                            egui::ComboBox::from_id_salt("saved-searches")
                                .selected_text("Saved searches")
                                .show_ui(ui, |ui| {
                                    for saved in &self.search.saved {
                                        if ui.button(&saved.label).clicked() {
                                            actions.push(Action::Load(saved.clone()));
                                        }
                                    }
                                });
                        }
                        if ui.button("Save search").clicked() {
                            actions.push(Action::Save);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    if self.search.running {
                        if ui.button("Cancel").clicked() {
                            actions.push(Action::Cancel);
                        }
                        ui.spinner();
                        ui.label(if self
                            .search
                            .cancel
                            .as_ref()
                            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
                        {
                            "Stopping search…"
                        } else {
                            "Searching…"
                        });
                    } else if ui.button("Search").clicked() {
                        actions.push(Action::Start);
                    }
                    ui.label(
                        RichText::new(
                            "Indexed folders use Windows Search (words, incl. Office/PDF). Otherwise: UTF-8 files up to 8 MiB; regex is case-insensitive.",
                        )
                        .small()
                        .weak(),
                    );
                });
                if let Some(error) = &self.search.error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let Some(report) = &self.search.report {
                    ui.separator();
                    if report.indexed {
                        ui.label(format!(
                            "{} result(s) from the Windows Search index{}{}",
                            report.results.len(),
                            if report.truncated { " · result limit reached" } else { "" },
                            if report.cancelled { " · cancelled" } else { "" },
                        ));
                    } else {
                        ui.label(format!(
                            "{} result(s) · {} traversal error(s) · {} large file(s) skipped · {} binary file(s) skipped{}{}",
                            report.results.len(),
                            report.error_count,
                            report.skipped_large,
                            report.skipped_binary,
                            if report.truncated { " · result limit reached" } else { "" },
                            if report.cancelled { " · cancelled" } else { "" },
                        ));
                    }
                    if let Some(note) = &report.note {
                        ui.label(RichText::new(note).small().weak());
                    }
                    for error in &report.errors {
                        ui.label(RichText::new(error).small().color(egui::Color32::LIGHT_RED));
                    }
                    egui::ScrollArea::vertical()
                        .max_height(380.0)
                        .show(ui, |ui| {
                            for result in &report.results {
                                result_row(ui, result, &mut actions);
                            }
                        });
                }
            });
        if !open {
            self.search.open = false;
            actions.push(Action::Cancel);
        }
        for action in actions {
            match action {
                Action::Start => self.start_search(),
                Action::Save => self.save_current_search(),
                Action::Load(saved) => self.apply_saved_search(saved),
                Action::Cancel => {
                    if let Some(cancel) = &self.search.cancel {
                        cancel.store(true, Ordering::Relaxed);
                    }
                }
                Action::Open(path, is_dir) => {
                    if is_dir {
                        self.navigate(self.active, path);
                    } else {
                        self.open_files(vec![path]);
                    }
                }
            }
        }
    }

    fn start_search(&mut self) {
        if self.search.running {
            return;
        }
        let request = match SearchRequest::new(
            PathBuf::from(self.search.root.trim()),
            self.search.name_pattern.clone(),
            self.search.content_pattern.clone(),
            self.search.regex,
            self.search.include_hidden,
        ) {
            Ok(request) => request,
            Err(error) => {
                self.search.error = Some(error);
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.cancel = Some(cancel.clone());
        self.search.running = true;
        self.search.error = None;
        self.search.report = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let use_index = self.settings.windows_search;
        thread::spawn(move || {
            let report = crate::search::run_best(request, use_index, &cancel);
            if tx.send(Msg::SearchCompleted(Box::new(report))).is_ok() {
                ctx.request_repaint();
            }
        });
    }
}

fn result_row(ui: &mut egui::Ui, result: &SearchResult, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        let label = result
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| result.path.display().to_string());
        if ui
            .button(if result.is_dir {
                format!("📁 {label}")
            } else {
                format!("📄 {label}")
            })
            .on_hover_text(result.path.display().to_string())
            .clicked()
        {
            actions.push(Action::Open(result.path.clone(), result.is_dir));
        }
        if let Some(size) = result.size {
            ui.label(myproject_core::format::format_size(size));
        }
        ui.label(
            RichText::new(
                result
                    .path
                    .parent()
                    .unwrap_or(&result.path)
                    .display()
                    .to_string(),
            )
            .weak(),
        );
    });
}
