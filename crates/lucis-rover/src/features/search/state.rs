//! Feature state and non-rendering logic.

use crate::{
    search::{self, Engines, FileKind, RequestError, SearchOptions, SearchReport, SearchRequest},
    services::tasks::{self, CancelToken, Task, Wake},
};
use lucis_rover_core::{entry::Entry, path_draft::PathDraft};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant, SystemTime},
};

/// How often a running search sends what it found to the file list.
const BATCH_EVERY: Duration = Duration::from_millis(250);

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
    pub(super) const ALL: [(DatePreset, &'static str); 6] = [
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
    pub(super) const ALL: [(SizePreset, &'static str, &'static str); 7] = [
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
pub(super) struct Form {
    pub(super) root: PathDraft,
    pub(super) name_pattern: String,
    pub(super) content_pattern: String,
    pub(super) regex: bool,
    pub(super) match_case: bool,
    pub(super) whole_word: bool,
    pub(super) include_hidden: bool,
    pub(super) kind: FileKind,
    pub(super) date: DatePreset,
    pub(super) date_from: String,
    pub(super) date_to: String,
    pub(super) size: SizePreset,
    pub(super) size_min: String,
    pub(super) size_max: String,
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub open: bool,
    pub(super) form: Form,
    request: Option<Running>,
    pub(super) report: Option<SearchReport>,
    pub(super) error: Option<String>,
    /// A form problem, shown at its field while the form is unchanged.
    pub(super) invalid: Option<Invalid>,
    pub(crate) saved: Vec<SavedSearch>,
    /// Results waiting to be shown in the file list.
    found: Option<Found>,
    pub(super) focus: bool,
    pub(super) filters_collapsed: bool,
    scopes: crate::services::search_scopes::Queries,
}

/// The part of the form a validation error points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Root,
    /// File name and containing text: at least one (or a filter) is needed.
    Criteria,
    Content,
    Dates,
    Sizes,
}

pub(super) struct Invalid {
    pub(super) field: Field,
    pub(super) message: String,
    /// The form when the error was found; any edit hides the error.
    pub(super) form: Form,
}

impl SearchState {
    /// The error to show at `field`, if the form hasn't changed since it was found.
    pub(super) fn invalid_at(&self, field: Field) -> Option<&str> {
        self.invalid
            .as_ref()
            .filter(|i| i.field == field && i.form == self.form)
            .map(|i| i.message.as_str())
    }
}

/// The request for the form; an empty folder field means `current` (the current folder).
pub(super) fn request(f: &Form, current: PathBuf) -> Result<SearchRequest, (Field, String)> {
    let mut o = options(f)?;
    if o.root.as_os_str().is_empty() {
        o.root = current;
    }
    SearchRequest::new(o).map_err(|error| {
        let field = match error {
            RequestError::NoCriteria => Field::Criteria,
            RequestError::NoRoot => Field::Root,
            RequestError::DateRange => Field::Dates,
            RequestError::SizeRange => Field::Sizes,
            RequestError::Regex(_) => Field::Content,
        };
        (field, error.to_string())
    })
}

struct Running {
    task: Task<SearchReport>,
    /// Entries found since the last batch, in the order found.
    batches: Receiver<Vec<Entry>>,
    cancel: CancelToken,
    started: Instant,
    target: Found,
}

/// Results for the file list: the tab that started the search shows them as a results page.
#[derive(Clone)]
pub(crate) struct Found {
    /// The side and tab id that started the search.
    pub(crate) side: usize,
    pub(crate) tab: u64,
    /// The folder searched; the tab goes there before showing the results.
    pub(crate) root: PathBuf,
    /// The page heading.
    pub(crate) label: String,
    /// Plain-text contents terms, for the list's matching-line hover.
    pub(crate) content_terms: Vec<String>,
    /// Open the results page with these; otherwise add them to the page on show.
    pub(crate) first: bool,
    /// Entries found since the last ones were taken.
    pub(crate) entries: Vec<Entry>,
    pub(crate) elapsed: Duration,
}

impl Found {
    /// What a search for `f` in `root`, started from `side`'s tab `tab`, will be shown as.
    pub(super) fn target(f: &Form, root: PathBuf, side: usize, tab: u64) -> Self {
        let text = [f.name_pattern.trim(), f.content_pattern.trim()]
            .into_iter()
            .find(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| f.kind.label().to_owned());
        let content = f.content_pattern.trim();
        Found {
            side,
            tab,
            root,
            label: format!("Search in files: {text}"),
            content_terms: if content.is_empty() || f.regex {
                Vec::new()
            } else {
                vec![content.to_owned()]
            },
            first: true,
            entries: Vec::new(),
            elapsed: Duration::ZERO,
        }
    }
}

impl SearchState {
    pub(super) fn toggle(&mut self, root: PathBuf) {
        if self.open && !self.running() {
            self.open = false;
            return;
        }
        if !self.running() && (self.form.root.text().is_empty() || self.report.is_none()) {
            self.form.root = root.into();
        }
        self.open = true;
        self.focus = true;
    }

    pub(super) fn running(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn stopping(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.cancel.is_cancelled())
    }

    pub(super) fn stop(&mut self) {
        if let Some(request) = &self.request {
            request.task.cancel();
        }
        self.scopes.cancel();
    }

    pub(super) fn close(&mut self) {
        self.stop();
        self.open = false;
    }

    pub(super) fn start(
        &mut self,
        request: SearchRequest,
        mut engines: Engines,
        target: Found,
        wake: &Wake,
    ) -> Result<(), String> {
        engines.scopes = Some(self.scopes.client(wake));
        self.start_worker(wake, target, move |cancel, on_hit| {
            search::run_best_with(request, engines, cancel.flag(), on_hit)
        })
    }

    /// Runs `work`, which reports each hit to its callback; hits reach the file list in batches.
    fn start_worker(
        &mut self,
        wake: &Wake,
        target: Found,
        work: impl FnOnce(&CancelToken, &mut dyn FnMut(&Path)) -> SearchReport + Send + 'static,
    ) -> Result<(), String> {
        if self.running() {
            return Err("Wait for the current search to finish.".into());
        }
        self.error = None;
        self.report = None;
        self.found = None;
        let cancel = CancelToken::default();
        let token = cancel.clone();
        let worker_wake = wake.clone();
        let (tx, batches) = mpsc::channel();
        let task = tasks::spawn("advanced-search", wake, cancel.clone(), move || {
            let mut batch = Vec::new();
            let mut sent = Instant::now();
            let report = work(&token, &mut |path| {
                // A hit that vanished since it was found has no entry and is left out.
                if let Ok(entry) = Entry::from_path(path) {
                    batch.push(entry);
                }
                if sent.elapsed() >= BATCH_EVERY && !batch.is_empty() {
                    sent = Instant::now();
                    // Fails only once the state is gone, when nobody wants the results.
                    if tx.send(std::mem::take(&mut batch)).is_ok() {
                        worker_wake.request();
                    }
                }
            });
            // The task's own completion wakes the UI for this last batch.
            if !batch.is_empty() {
                tx.send(batch).ok();
            }
            report
        })
        .map_err(|error| error.to_string())?;
        // The page opens at once and fills as results come in.
        self.found = Some(target.clone());
        self.request = Some(Running {
            task,
            batches,
            cancel,
            started: Instant::now(),
            target,
        });
        Ok(())
    }

    /// Adds `entries` to the results waiting for the file list.
    fn add_found(&mut self, target: &Found, entries: Vec<Entry>, elapsed: Duration) {
        let found = self.found.get_or_insert_with(|| Found {
            first: false,
            ..target.clone()
        });
        found.entries.extend(entries);
        found.elapsed = elapsed;
    }

    /// Results for the file list since the last call.
    pub(crate) fn take_found(&mut self) -> Option<Found> {
        self.found.take()
    }

    pub(crate) fn poll(&mut self) -> Option<String> {
        let mut notices = self.scopes.poll();
        let Some(mut running) = self.request.take() else {
            return self.notify(notices);
        };
        // Taken before the batches, so every batch sent before the end is read below.
        let result = running.task.try_take();
        let entries: Vec<Entry> = running.batches.try_iter().flatten().collect();
        if !entries.is_empty() || result.is_some() {
            self.add_found(&running.target, entries, running.started.elapsed());
        }
        match result {
            None => self.request = Some(running),
            Some(Ok(report)) => self.report = Some(report),
            Some(Err(error)) => notices.push(error.to_string()),
        }
        self.notify(notices)
    }

    fn notify(&mut self, notices: Vec<String>) -> Option<String> {
        if notices.is_empty() {
            None
        } else {
            let message = notices.join("\n");
            self.error = Some(message.clone());
            Some(message)
        }
    }
}

/// Windows saving at once keep each other's saved searches; a saved search is identified by all
/// of it, as saving the same search again replaces it.
pub(crate) const SAVED_ITEMS: crate::services::stores::json::ItemKeys = &[("", &[])];

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct SavedSearch {
    pub(super) label: String,
    #[serde(flatten)]
    pub(super) form: Form,
}

/// Turns the form into search options, resolving date and size presets.
pub(super) fn options(f: &Form) -> Result<SearchOptions, (Field, String)> {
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
            let parse = |s: &str, what: &str| -> Result<Option<NaiveDate>, (Field, String)> {
                let s = s.trim();
                if s.is_empty() {
                    return Ok(None);
                }
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map(Some)
                    .map_err(|_| {
                        (
                            Field::Dates,
                            format!("The {what} date should look like 2024-12-31."),
                        )
                    })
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
        SizePreset::Custom => {
            let size = |s: &str| parse_size(s).map_err(|e| (Field::Sizes, e));
            (size(&f.size_min)?, size(&f.size_max)?)
        }
    };
    Ok(SearchOptions {
        root: f.root.value().into_owned(),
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
pub(super) fn parse_size(s: &str) -> Result<Option<u64>, String> {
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

/// Short labels for the filters that differ from their defaults.
pub(super) fn active_filters(f: &Form) -> Vec<String> {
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

#[cfg(test)]
mod tests;
