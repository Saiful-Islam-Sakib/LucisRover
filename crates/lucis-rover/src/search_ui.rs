//! "Search in files": a glass drawer on the right of the window with name, contents, type, date
//! and size filters; runs the search on a thread and lists results under the form.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Key, Layout, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use serde::{Deserialize, Serialize};

use crate::{
    app::{App, Msg},
    fonts,
    search::{FileKind, SearchOptions, SearchReport, SearchRequest, SearchResult},
    theme::{self, Theme, glyph},
};

pub(crate) const DRAWER_W: f32 = 392.0;
const ROW_H: f32 = 46.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum DatePreset {
    #[default]
    Any,
    Today,
    Week,
    Month,
    Year,
    Custom,
}

impl DatePreset {
    const ALL: [(DatePreset, &'static str); 6] = [
        (DatePreset::Any, "Any time"),
        (DatePreset::Today, "Today"),
        (DatePreset::Week, "Last 7 days"),
        (DatePreset::Month, "Last 30 days"),
        (DatePreset::Year, "This year"),
        (DatePreset::Custom, "Custom…"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum SizePreset {
    #[default]
    Any,
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
    Custom,
}

impl SizePreset {
    const ALL: [(SizePreset, &'static str, &'static str); 7] = [
        (SizePreset::Any, "Any size", ""),
        (SizePreset::Tiny, "Tiny", "Under 16 KB"),
        (SizePreset::Small, "Small", "16 KB – 1 MB"),
        (SizePreset::Medium, "Medium", "1 – 128 MB"),
        (SizePreset::Large, "Large", "128 MB – 1 GB"),
        (SizePreset::Huge, "Huge", "Over 1 GB"),
        (SizePreset::Custom, "Custom…", ""),
    ];
}

/// The form's fields; also what a saved search stores.
#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct Form {
    root: String,
    name_pattern: String,
    content_pattern: String,
    regex: bool,
    match_case: bool,
    whole_word: bool,
    include_hidden: bool,
    kind: FileKind,
    date: DatePreset,
    date_from: String,
    date_to: String,
    size: SizePreset,
    size_min: String,
    size_max: String,
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub open: bool,
    form: Form,
    running: bool,
    cancel: Option<Arc<AtomicBool>>,
    report: Option<SearchReport>,
    error: Option<String>,
    saved: Vec<SavedSearch>,
    selected: Option<usize>,
    focus: bool,
    filters_collapsed: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedSearch {
    label: String,
    #[serde(flatten)]
    form: Form,
}

enum Action {
    Start,
    Cancel,
    Close,
    Reset,
    Save,
    Load(Form),
    Forget(usize),
    Open(PathBuf, bool),
    Reveal(PathBuf),
    CopyPath(PathBuf),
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

    fn write_saved_searches(&mut self) {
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

    fn save_current_search(&mut self) {
        let f = &self.search.form;
        let query = [f.name_pattern.trim(), f.content_pattern.trim()]
            .into_iter()
            .find(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| (f.kind != FileKind::Any).then(|| f.kind.label().to_owned()));
        let Some(query) = query else {
            self.search.error = Some("Enter something to search for before saving.".into());
            return;
        };
        let root_name = PathBuf::from(f.root.trim())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| f.root.clone());
        let saved = SavedSearch {
            label: format!("{query} · {root_name}"),
            form: f.clone(),
        };
        self.search.saved.retain(|entry| entry.form != saved.form);
        self.search.saved.push(saved);
        if self.search.saved.len() > 50 {
            self.search.saved.remove(0);
        }
        self.write_saved_searches();
    }

    pub(crate) fn open_search(&mut self) {
        if self.search.open && !self.search.running {
            self.search.open = false;
            return;
        }
        if self.search.form.root.is_empty() || self.search.report.is_none() {
            self.search.form.root = self.default_search_root();
        }
        self.search.open = true;
        self.search.focus = true;
    }

    fn default_search_root(&self) -> String {
        self.current(self.active)
            .or_else(dirs::home_dir)
            .map(|path| crate::win::long_path(path).to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub(crate) fn search_completed(&mut self, report: SearchReport) {
        self.search.running = false;
        self.search.cancel = None;
        self.search.selected = None;
        self.search.report = Some(report);
    }

    /// The drawer's contents, inside the right panel the app reserves while it's open.
    pub(crate) fn search_drawer(&mut self, ui: &mut Ui) {
        let t = Theme::get(ui.ctx());
        let mut actions = Vec::new();
        let full = ui.max_rect();
        if t.liquid.is_none() {
            ui.painter()
                .vline(full.left() + 0.5, full.y_range(), Stroke::new(1.0, t.line));
        }
        ui.add_space(14.0);
        header(ui, &t, &mut actions);
        ui.add_space(10.0);

        let has_results = self.search.report.is_some() || self.search.running;
        let form_h = if has_results {
            (ui.available_height() * 0.62).max(220.0)
        } else {
            ui.available_height() - 64.0
        };
        egui::ScrollArea::vertical()
            .id_salt("search-form")
            .max_height(form_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add_space(2.0);
                self.form_ui(ui, &t, &mut actions);
                ui.add_space(6.0);
            });
        ui.add_space(8.0);
        self.footer(ui, &t, &mut actions);
        if let Some(error) = &self.search.error {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                theme::paint_glyph(
                    ui,
                    ui.cursor().min + Vec2::new(7.0, 9.0),
                    glyph::WARNING,
                    13.0,
                    t.danger,
                );
                ui.add_space(20.0);
                ui.label(RichText::new(error).color(t.danger).size(t.small() + 0.5));
            });
        }
        if has_results {
            ui.add_space(10.0);
            self.results_ui(ui, &t, &mut actions);
        }
        for action in actions {
            self.search_action(action);
        }
    }

    fn search_action(&mut self, action: Action) {
        match action {
            Action::Start => self.start_search(),
            Action::Cancel => self.cancel_search(),
            Action::Close => {
                self.cancel_search();
                self.search.open = false;
            }
            Action::Reset => {
                let root = std::mem::take(&mut self.search.form.root);
                self.search.form = Form {
                    root,
                    ..Form::default()
                };
                self.search.error = None;
            }
            Action::Save => self.save_current_search(),
            Action::Load(form) => {
                self.search.form = form;
                self.search.error = None;
                self.start_search();
            }
            Action::Forget(i) => {
                if i < self.search.saved.len() {
                    self.search.saved.remove(i);
                    self.write_saved_searches();
                }
            }
            Action::Open(path, is_dir) => {
                if is_dir {
                    self.navigate(self.active, path);
                } else {
                    self.open_files(vec![path]);
                }
            }
            Action::Reveal(path) => {
                if let Some(dir) = path.parent() {
                    let s = self.active;
                    self.sides[s].address = None;
                    self.pane_mut(s).navigate_selecting(dir.to_path_buf(), path);
                }
            }
            Action::CopyPath(path) => self.ctx.copy_text(path.display().to_string()),
        }
    }

    fn cancel_search(&mut self) {
        if let Some(cancel) = &self.search.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn form_ui(&mut self, ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>) {
        let enabled = !self.search.running;
        let current = self.default_search_root();
        let f = &mut self.search.form;
        let collapsed = &mut self.search.filters_collapsed;
        let pad = 18.0;
        let mut submit = false;
        let inner = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - pad);
                    add(ui);
                });
            });
        };
        ui.add_enabled_ui(enabled, |ui| {
            inner(ui, &mut |ui| {
                heading(ui, t, "Look in");
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 40.0;
                    let r = field(
                        ui,
                        t,
                        "root",
                        &mut f.root,
                        "Folder path",
                        Some(glyph::FOLDER),
                        w,
                    );
                    submit |= entered(ui, &r);
                    let here = theme::icon_button_sized(ui, glyph::HOME, true, 34.0, 14.0)
                        .on_hover_text("Use the current folder");
                    if here.clicked() {
                        f.root = current.clone();
                    }
                });

                heading(ui, t, "File name");
                let w = ui.available_width();
                let name = field(
                    ui,
                    t,
                    "name",
                    &mut f.name_pattern,
                    "e.g. report or *.pdf",
                    Some(glyph::DOCUMENT),
                    w,
                );
                submit |= entered(ui, &name);
                if std::mem::take(&mut self.search.focus) {
                    name.request_focus();
                }

                heading(ui, t, "Containing text");
                let r = field(
                    ui,
                    t,
                    "content",
                    &mut f.content_pattern,
                    "Words or phrase inside files",
                    Some(glyph::SEARCH),
                    w,
                );
                submit |= entered(ui, &r);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    toggle_chip(ui, t, "Aa", "Match case", &mut f.match_case);
                    toggle_chip(ui, t, "ab", "Whole word", &mut f.whole_word);
                    toggle_chip(ui, t, ".*", "Regex", &mut f.regex);
                });

                if filters_header(ui, t, f, *collapsed) {
                    *collapsed = !*collapsed;
                }
                if *collapsed {
                    return;
                }
                heading(ui, t, "File type");
                chips(ui, |ui| {
                    for k in FileKind::ALL {
                        if chip(ui, t, k.label(), f.kind == k).clicked() {
                            f.kind = k;
                        }
                    }
                });

                heading(ui, t, "Date modified");
                chips(ui, |ui| {
                    for (d, label) in DatePreset::ALL {
                        if chip(ui, t, label, f.date == d).clicked() {
                            f.date = d;
                        }
                    }
                });
                if f.date == DatePreset::Custom {
                    ui.add_space(6.0);
                    submit |= range_fields(
                        ui,
                        t,
                        ("from", &mut f.date_from),
                        ("to", &mut f.date_to),
                        "YYYY-MM-DD",
                    );
                }

                heading(ui, t, "Size");
                chips(ui, |ui| {
                    for (s, label, tip) in SizePreset::ALL {
                        let r = chip(ui, t, label, f.size == s);
                        let r = if tip.is_empty() {
                            r
                        } else {
                            r.on_hover_text(tip)
                        };
                        if r.clicked() {
                            f.size = s;
                        }
                    }
                });
                if f.size == SizePreset::Custom {
                    ui.add_space(6.0);
                    submit |= range_fields(
                        ui,
                        t,
                        ("min", &mut f.size_min),
                        ("max", &mut f.size_max),
                        "e.g. 10 MB",
                    );
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    switch(ui, t, &mut f.include_hidden);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Include hidden and system files").color(t.text));
                });
            });
        });
        if submit && enabled {
            actions.push(Action::Start);
        }
    }

    fn footer(&mut self, ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_enabled_ui(!self.search.running, |ui| {
                let saved = ghost_button(ui, t, Some(glyph::STAR), "Saved", true)
                    .on_hover_text("Saved searches");
                egui::Popup::menu(&saved).show(|ui| {
                    ui.set_min_width(240.0);
                    if ui.button(theme::mi("Save this search")).clicked() {
                        actions.push(Action::Save);
                    }
                    if !self.search.saved.is_empty() {
                        ui.separator();
                    }
                    for (i, s) in self.search.saved.iter().enumerate().rev() {
                        let r = ui.button(&s.label);
                        if r.clicked() {
                            actions.push(Action::Load(s.form.clone()));
                        }
                        r.context_menu(|ui| {
                            if ui.button(theme::mi("Remove")).clicked() {
                                actions.push(Action::Forget(i));
                            }
                        });
                    }
                });
                if ghost_button(ui, t, None, "Reset", false)
                    .on_hover_text("Clear all fields and filters")
                    .clicked()
                {
                    actions.push(Action::Reset);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(18.0);
                if self.search.running {
                    if primary_button(ui, t, glyph::CLOSE, "Stop").clicked() {
                        actions.push(Action::Cancel);
                    }
                } else if primary_button(ui, t, glyph::SEARCH, "Search")
                    .on_hover_text("Enter")
                    .clicked()
                {
                    actions.push(Action::Start);
                }
            });
        });
    }

    fn results_ui(&mut self, ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>) {
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(
            r.left() + 18.0..=r.right() - 18.0,
            r.top(),
            Stroke::new(1.0, t.line),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            if self.search.running {
                ui.add(egui::Spinner::new().size(14.0).color(t.accent));
                let stopping = self
                    .search
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(Ordering::Relaxed));
                ui.label(
                    RichText::new(if stopping {
                        "Stopping…"
                    } else {
                        "Searching…"
                    })
                    .color(t.muted),
                );
                return;
            }
            let Some(report) = &self.search.report else {
                return;
            };
            let n = report.results.len();
            ui.label(
                RichText::new(match n {
                    0 => "No results".to_owned(),
                    1 => "1 result".to_owned(),
                    n => format!("{n} results"),
                })
                .font(FontId::new(t.font, fonts::semibold()))
                .color(t.text),
            );
            let mut meta = Vec::new();
            if report.indexed && report.note.is_none() {
                meta.push("from Windows Search".to_owned());
            } else if report.indexed {
                meta.push("from the index".to_owned());
            }
            if report.truncated {
                meta.push("limit reached".to_owned());
            }
            if report.cancelled {
                meta.push("stopped".to_owned());
            }
            if !meta.is_empty() {
                ui.label(
                    RichText::new(meta.join(" · "))
                        .color(t.muted)
                        .size(t.small()),
                );
            }
            let mut notes = Vec::new();
            if let Some(n) = &report.note {
                notes.push(n.clone());
            }
            if report.skipped_large + report.skipped_binary > 0 {
                notes.push(format!(
                    "Skipped {} large and {} binary file(s) when matching text.",
                    report.skipped_large, report.skipped_binary
                ));
            }
            if report.error_count > 0 {
                notes.push(format!(
                    "{} folder(s) couldn't be read:",
                    report.error_count
                ));
                notes.extend(report.errors.iter().cloned());
            }
            if !notes.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(18.0);
                    let color = if report.error_count > 0 {
                        t.warn
                    } else {
                        t.muted
                    };
                    let g = if report.error_count > 0 {
                        glyph::WARNING
                    } else {
                        glyph::INFO
                    };
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                    theme::paint_glyph(ui, rect.center(), g, 13.0, color);
                    resp.on_hover_ui(|ui| {
                        ui.set_max_width(360.0);
                        for n in &notes {
                            ui.label(n);
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
        let Some(report) = &self.search.report else {
            return;
        };
        if report.results.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                theme::paint_glyph(
                    ui,
                    ui.cursor().min + Vec2::new(ui.available_width() / 2.0, 14.0),
                    glyph::SEARCH,
                    26.0,
                    t.faint,
                );
                ui.add_space(36.0);
                ui.label(
                    RichText::new("Try a broader name or fewer filters.")
                        .color(t.muted)
                        .size(t.small() + 0.5),
                );
            });
            return;
        }
        let mut selected = self.search.selected;
        egui::ScrollArea::vertical()
            .id_salt("search-results")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, report.results.len(), |ui, range| {
                for i in range {
                    let res = &report.results[i];
                    let resp = result_row(ui, t, res, selected == Some(i));
                    if resp.clicked() {
                        selected = Some(i);
                    }
                    if resp.double_clicked() {
                        actions.push(Action::Open(res.path.clone(), res.is_dir));
                    }
                    resp.context_menu(|ui| {
                        selected = Some(i);
                        if ui.button(theme::mi("Open")).clicked() {
                            actions.push(Action::Open(res.path.clone(), res.is_dir));
                        }
                        if ui.button(theme::mi("Open containing folder")).clicked() {
                            actions.push(Action::Reveal(res.path.clone()));
                        }
                        ui.separator();
                        if ui.button(theme::mi("Copy path")).clicked() {
                            actions.push(Action::CopyPath(res.path.clone()));
                        }
                    });
                }
            });
        self.search.selected = selected;
        if !ui.memory(|m| m.focused().is_some())
            && let Some(i) = selected
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(res) = report.results.get(i)
        {
            actions.push(Action::Open(res.path.clone(), res.is_dir));
        }
    }

    fn start_search(&mut self) {
        self.search.filters_collapsed = true;
        if self.search.running {
            return;
        }
        let request = match options(&self.search.form).and_then(SearchRequest::new) {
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
        self.search.selected = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let engines = crate::search::Engines {
            windows_search: self.settings.windows_search,
            everything: self.settings.everything_ipc,
            content: self.content.shared().cloned(),
        };
        thread::spawn(move || {
            let report = crate::search::run_best(request, engines, &cancel);
            if tx.send(Msg::SearchCompleted(Box::new(report))).is_ok() {
                ctx.request_repaint();
            }
        });
    }
}

/// Turns the form into search options, resolving date and size presets.
fn options(f: &Form) -> Result<SearchOptions, String> {
    use chrono::{Datelike, Local, NaiveDate, TimeZone};
    let midnight = |d: NaiveDate| -> Option<SystemTime> {
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()
            .map(SystemTime::from)
    };
    let today = Local::now().date_naive();
    let day = Duration::from_secs(86_400);
    let modified = match f.date {
        DatePreset::Any => (None, None),
        DatePreset::Today => (midnight(today), None),
        DatePreset::Week => (Some(SystemTime::now() - day * 7), None),
        DatePreset::Month => (Some(SystemTime::now() - day * 30), None),
        DatePreset::Year => (
            NaiveDate::from_ymd_opt(today.year(), 1, 1).and_then(midnight),
            None,
        ),
        DatePreset::Custom => {
            let parse = |s: &str, what: &str| -> Result<Option<NaiveDate>, String> {
                let s = s.trim();
                if s.is_empty() {
                    return Ok(None);
                }
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map(Some)
                    .map_err(|_| format!("The {what} date should look like 2024-12-31."))
            };
            let from = parse(&f.date_from, "\"from\"")?;
            let to = parse(&f.date_to, "\"to\"")?;
            // "To" includes that whole day.
            (
                from.and_then(midnight),
                to.and_then(|d| d.succ_opt()).and_then(midnight),
            )
        }
    };
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    let size = match f.size {
        SizePreset::Any => (None, None),
        SizePreset::Tiny => (None, Some(16 * KB)),
        SizePreset::Small => (Some(16 * KB), Some(MB)),
        SizePreset::Medium => (Some(MB), Some(128 * MB)),
        SizePreset::Large => (Some(128 * MB), Some(GB)),
        SizePreset::Huge => (Some(GB), None),
        SizePreset::Custom => (parse_size(&f.size_min)?, parse_size(&f.size_max)?),
    };
    Ok(SearchOptions {
        root: PathBuf::from(f.root.trim()),
        name_pattern: f.name_pattern.clone(),
        content_pattern: f.content_pattern.clone(),
        regex: f.regex,
        match_case: f.match_case,
        whole_word: f.whole_word,
        include_hidden: f.include_hidden,
        kind: f.kind,
        modified,
        size,
    })
}

/// `10`, `10 mb`, `1.5GB`, `512 kb`, `0 b`; a bare number means megabytes.
fn parse_size(s: &str) -> Result<Option<u64>, String> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let bad = || format!("Couldn't read the size \"{s}\"; try 10 MB or 1.5 GB.");
    let n: f64 = num.parse().map_err(|_| bad())?;
    let mult = match unit.trim() {
        "" | "m" | "mb" => 1u64 << 20,
        "b" | "byte" | "bytes" => 1,
        "k" | "kb" => 1 << 10,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        _ => return Err(bad()),
    };
    Ok(Some((n * mult as f64).round() as u64))
}

// ---- building blocks ------------------------------------------------------------------

fn header(ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
        theme::gloss_fill(ui.painter(), badge, 10.0, t.accent_soft, t);
        theme::paint_glyph(ui, badge.center(), glyph::SEARCH, 17.0, t.accent);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new("Search in files")
                    .font(FontId::new(t.font + 3.0, fonts::semibold()))
                    .color(t.text),
            );
            ui.label(
                RichText::new("Name, text, type, date and size")
                    .size(t.small() + 0.5)
                    .color(t.muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(12.0);
            if theme::icon_button_sized(ui, glyph::CLOSE, true, 32.0, 11.0)
                .on_hover_text("Close (Ctrl+Shift+F)")
                .clicked()
            {
                actions.push(Action::Close);
            }
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            theme::paint_glyph(ui, rect.center(), glyph::INFO, 13.0, t.muted);
            resp.on_hover_ui(|ui| {
                ui.set_max_width(320.0);
                ui.label(
                    "Indexed folders are searched with Windows Search (words, including Office \
                     and PDF). Other folders are read directly: UTF-8 text files up to 8 MB.",
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Match case and Regex always read files directly.")
                        .color(t.muted),
                );
            });
        });
    });
}

/// Short labels for the filters that differ from their defaults.
fn active_filters(f: &Form) -> Vec<String> {
    let mut out = Vec::new();
    if f.kind != FileKind::Any {
        out.push(f.kind.label().to_owned());
    }
    if f.date != DatePreset::Any {
        let label = DatePreset::ALL
            .iter()
            .find(|(d, _)| *d == f.date)
            .map_or("", |d| d.1);
        out.push(label.to_owned());
    }
    if f.size != SizePreset::Any {
        let label = SizePreset::ALL
            .iter()
            .find(|(s, ..)| *s == f.size)
            .map_or("", |s| s.1);
        out.push(format!("{label} size"));
    }
    if f.include_hidden {
        out.push("Hidden".to_owned());
    }
    out
}

/// The "Filters" row: a heading, a summary of active filters and a chevron. Returns true when clicked.
fn filters_header(ui: &mut Ui, t: &Theme, f: &Form, collapsed: bool) -> bool {
    ui.add_space(12.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.expand2(Vec2::new(6.0, 0.0)), 6, t.hover);
    }
    let p = ui.painter();
    p.text(
        Pos2::new(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        "FILTERS",
        FontId::new(t.small() - 0.5, fonts::semibold()),
        t.muted,
    );
    let active = active_filters(f);
    let summary = if active.is_empty() {
        "None".to_owned()
    } else {
        active.join(" · ")
    };
    let right = rect.right() - 22.0;
    let galley = p.layout_no_wrap(
        summary,
        FontId::proportional(t.small()),
        if active.is_empty() { t.faint } else { t.accent },
    );
    let w = galley.size().x.min(right - rect.left() - 80.0);
    let pos = Pos2::new(right - w, rect.center().y - galley.size().y / 2.0);
    p.with_clip_rect(Rect::from_min_max(pos, Pos2::new(right, rect.bottom())))
        .galley(pos, galley, t.text);
    let chevron = if collapsed {
        glyph::CHEVRON_DOWN
    } else {
        glyph::CHEVRON_UP
    };
    theme::paint_glyph(
        ui,
        Pos2::new(rect.right() - 7.0, rect.center().y),
        chevron,
        11.0,
        t.muted,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(crate) fn heading(ui: &mut Ui, t: &Theme, label: &str) {
    ui.add_space(14.0);
    ui.label(
        RichText::new(label.to_uppercase())
            .font(FontId::new(t.small() - 0.5, fonts::semibold()))
            .color(t.muted),
    );
    ui.add_space(5.0);
}

/// A rounded text field with an optional leading icon; the border lights up while focused.
pub(crate) fn field(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    icon: Option<char>,
    width: f32,
) -> Response {
    field_impl(ui, t, key, text, hint, icon, width, false)
}

/// [ield] with the text masked, for passwords.
pub(crate) fn secret_field(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    field_impl(ui, t, key, text, hint, None, width, true)
}

#[allow(clippy::too_many_arguments)]
fn field_impl(
    ui: &mut Ui,
    t: &Theme,
    key: &str,
    text: &mut String,
    hint: &str,
    icon: Option<char>,
    width: f32,
    password: bool,
) -> Response {
    let id = ui.make_persistent_id(("search-field", key));
    let focused = ui.memory(|m| m.has_focus(id));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let fill = field_fill(t);
    let fr = t.round(7.0, rect.height());
    ui.painter().rect(
        rect,
        fr,
        fill,
        Stroke::new(
            if focused { 1.5 } else { 1.0 },
            if focused { t.accent } else { t.line },
        ),
        StrokeKind::Inside,
    );
    theme::sheen(ui.painter(), rect, fr, t, 0.35, false);
    let mut left = rect.left() + 12.0;
    if let Some(g) = icon {
        theme::paint_glyph(
            ui,
            Pos2::new(left + 7.0, rect.center().y),
            g,
            13.0,
            if focused { t.accent } else { t.muted },
        );
        left += 22.0;
    }
    let inner = Rect::from_x_y_ranges(left..=rect.right() - 8.0, rect.y_range());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child
        .centered_and_justified(|ui| {
            ui.add(
                TextEdit::singleline(text)
                    .id(id)
                    .password(password)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new(hint).color(t.faint))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(inner.width()),
            )
        })
        .inner
}

pub(crate) fn field_fill(t: &Theme) -> Color32 {
    if t.liquid.is_some() {
        return if t.dark {
            Color32::from_black_alpha(56)
        } else {
            Color32::from_white_alpha(120)
        };
    }
    let s = t.surface;
    let a = if t.dark { 0.55 } else { 0.8 };
    Color32::from_rgba_unmultiplied(s.r(), s.g(), s.b(), (a * 255.0) as u8)
}

fn range_fields(
    ui: &mut Ui,
    t: &Theme,
    from: (&str, &mut String),
    to: (&str, &mut String),
    hint: &str,
) -> bool {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 30.0) / 2.0;
        let a = field(ui, t, from.0, from.1, &format!("From  {hint}"), None, w);
        let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 34.0), Sense::hover());
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            "–",
            FontId::proportional(t.font),
            t.muted,
        );
        let b = field(ui, t, to.0, to.1, &format!("To  {hint}"), None, w);
        entered(ui, &a) || entered(ui, &b)
    })
    .inner
}

/// Enter pressed in a single-line field (which drops focus on Enter).
fn entered(ui: &Ui, r: &Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn chips(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        add(ui);
    });
}

/// A pill that shows a choice; the chosen one is tinted with the accent.
pub(crate) fn chip(ui: &mut Ui, t: &Theme, label: &str, on: bool) -> Response {
    let font = FontId::proportional(t.small() + 1.0);
    let color = if on { t.accent } else { t.text };
    let g = theme::galley(ui, label, font, color, f32::INFINITY);
    let size = Vec2::new(g.size().x + 24.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let radius = CornerRadius::same(14);
    if on {
        theme::gloss_fill(ui.painter(), rect, 14.0, t.accent_soft, t);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    } else {
        let fill = if resp.hovered() {
            t.hover
        } else {
            field_fill(t)
        };
        theme::gloss_fill(ui.painter(), rect, 14.0, fill, t);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.0, t.line), StrokeKind::Inside);
    }
    ui.painter()
        .galley(rect.center() - g.size() / 2.0, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// An on/off chip with a short monospace symbol, like the find bars in code editors.
fn toggle_chip(ui: &mut Ui, t: &Theme, symbol: &str, label: &str, on: &mut bool) {
    let text = format!("{symbol}  {label}");
    if chip(ui, t, &text, *on).clicked() {
        *on = !*on;
    }
}

pub(crate) fn switch(ui: &mut Ui, t: &Theme, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let k = ui.ctx().animate_bool(resp.id, *on);
    let (fill, stroke) = if *on {
        (t.accent, Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, t.muted))
    };
    ui.painter()
        .rect(rect, 10, fill, stroke, StrokeKind::Inside);
    theme::sheen(ui.painter(), rect, 10.0, t, 0.6, false);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, k);
    let knob = if *on { t.on_accent() } else { t.muted };
    ui.painter().circle_filled(
        Pos2::new(x, rect.center().y),
        if resp.hovered() { 6.0 } else { 5.0 },
        knob,
    );
    resp
}

pub(crate) fn primary_button(ui: &mut Ui, t: &Theme, g: char, label: &str) -> Response {
    let font = FontId::new(t.label(), fonts::semibold());
    let fg = t.on_accent();
    let lab = theme::galley(ui, label, font, fg, f32::INFINITY);
    let size = Vec2::new(lab.size().x + 52.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        theme::mix(t.accent, Color32::BLACK, 0.15)
    } else if resp.hovered() {
        theme::mix(t.accent, Color32::WHITE, 0.08)
    } else {
        t.accent
    };
    ui.painter().rect_filled(rect, 8, fill);
    theme::sheen(ui.painter(), rect, 8.0, t, 1.6, true);
    theme::paint_glyph(
        ui,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        g,
        12.0,
        fg,
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - lab.size().y / 2.0),
        lab,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn ghost_button(
    ui: &mut Ui,
    t: &Theme,
    g: Option<char>,
    label: &str,
    chevron: bool,
) -> Response {
    let font = FontId::proportional(t.label());
    let fg = if ui.is_enabled() { t.text } else { t.faint };
    let lab = theme::galley(ui, label, font, fg, f32::INFINITY);
    let mut w = lab.size().x + 24.0;
    if g.is_some() {
        w += 20.0;
    }
    if chevron {
        w += 14.0;
    }
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
    let fill = if resp.hovered() {
        t.hover
    } else {
        field_fill(t)
    };
    theme::gloss_fill(ui.painter(), rect, 8.0, fill, t);
    ui.painter()
        .rect_stroke(rect, 8, Stroke::new(1.0, t.line), StrokeKind::Inside);
    let mut x = rect.left() + 12.0;
    if let Some(g) = g {
        theme::paint_glyph(ui, Pos2::new(x + 7.0, rect.center().y), g, 13.0, t.muted);
        x += 20.0;
    }
    let lw = lab.size().x;
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - lab.size().y / 2.0), lab, fg);
    if chevron {
        theme::paint_glyph(
            ui,
            Pos2::new(x + lw + 10.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.muted,
        );
    }
    resp
}

fn result_row(ui: &mut Ui, t: &Theme, res: &SearchResult, selected: bool) -> Response {
    let (full, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let rect = full.shrink2(Vec2::new(10.0, 2.0));
    if selected {
        theme::gloss_fill(ui.painter(), rect, 7.0, t.selected, t);
    } else if resp.hovered() {
        theme::gloss_fill(ui.painter(), rect, 7.0, t.hover, t);
    }
    let icon = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Vec2::splat(24.0),
    );
    let ext = res
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if res.is_dir {
        theme::paint_folder(ui, icon, t);
    } else {
        theme::paint_file_badge(ui, icon, &ext, t);
    }
    let name = res
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| res.path.display().to_string());
    let folder = res.path.parent().map(display_dir).unwrap_or_default();
    let size = res
        .size
        .filter(|_| !res.is_dir)
        .map(lucis_rover_core::format::format_size);
    let mut right = rect.right() - 10.0;
    if let Some(size) = &size {
        let g = theme::galley(ui, size, FontId::proportional(t.small()), t.muted, 90.0);
        right -= g.size().x;
        ui.painter()
            .galley(Pos2::new(right, rect.top() + 7.0), g, t.muted);
        right -= 10.0;
    }
    let x = rect.left() + 44.0;
    theme::paint_text(
        ui,
        Rect::from_x_y_ranges(x..=right, rect.top() + 3.0..=rect.center().y + 1.0),
        &name,
        FontId::proportional(t.font - 0.5),
        if selected { t.accent } else { t.text },
        false,
    );
    theme::paint_text(
        ui,
        Rect::from_x_y_ranges(
            x..=rect.right() - 10.0,
            rect.center().y + 1.0..=rect.bottom() - 4.0,
        ),
        res.snippet.as_deref().unwrap_or(&folder),
        FontId::proportional(t.small()),
        if res.snippet.is_some() {
            t.text
        } else {
            t.muted
        },
        false,
    );
    resp.on_hover_text(match &res.snippet {
        Some(s) => format!("{}\n\n{s}", res.path.display()),
        None => res.path.display().to_string(),
    })
}

fn display_dir(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\UNC\")
        .map(|r| format!(r"\\{r}"))
        .or_else(|| s.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size(""), Ok(None));
        assert_eq!(parse_size("10"), Ok(Some(10 << 20)));
        assert_eq!(parse_size("1.5 GB"), Ok(Some(3 << 29)));
        assert_eq!(parse_size("512kb"), Ok(Some(512 << 10)));
        assert_eq!(parse_size("7 b"), Ok(Some(7)));
        assert!(parse_size("ten").is_err());
        assert!(parse_size("5 parsecs").is_err());
    }

    #[test]
    fn custom_dates_include_the_whole_end_day() {
        let f = Form {
            root: "C:\\".into(),
            date: DatePreset::Custom,
            date_from: "2024-01-01".into(),
            date_to: "2024-01-01".into(),
            ..Form::default()
        };
        let (from, to) = options(&f).unwrap().modified;
        let span = to.unwrap().duration_since(from.unwrap()).unwrap();
        assert_eq!(span, Duration::from_secs(86_400));
        let bad = Form {
            date_from: "01/02/2024".into(),
            ..f
        };
        assert!(options(&bad).is_err());
    }

    #[test]
    fn old_saved_searches_still_load() {
        let old = r#"[{"label":"x · src","root":"C:\\src","name_pattern":"*.rs",
            "content_pattern":"","regex":false,"include_hidden":true}]"#;
        let saved: Vec<SavedSearch> = serde_json::from_str(old).unwrap();
        assert_eq!(saved[0].form.name_pattern, "*.rs");
        assert!(saved[0].form.include_hidden);
        assert_eq!(saved[0].form.kind, FileKind::Any);
    }
}
