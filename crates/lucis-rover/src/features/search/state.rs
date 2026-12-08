//! Feature state and non-rendering logic.

use crate::search::{FileKind, SearchOptions, SearchReport};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, SystemTime},
};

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
    pub(super) root: String,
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
    pub(super) running: bool,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) report: Option<SearchReport>,
    pub(super) error: Option<String>,
    pub(super) saved: Vec<SavedSearch>,
    pub(super) selected: Option<usize>,
    pub(super) focus: bool,
    pub(super) filters_collapsed: bool,
}

impl SearchState {
    pub(super) fn toggle(&mut self, root: String) {
        if self.open && !self.running {
            self.open = false;
            return;
        }
        if !self.running && (self.form.root.is_empty() || self.report.is_none()) {
            self.form.root = root;
        }
        self.open = true;
        self.focus = true;
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct SavedSearch {
    pub(super) label: String,
    #[serde(flatten)]
    pub(super) form: Form,
}

/// Turns the form into search options, resolving date and size presets.
pub(super) fn options(f: &Form) -> Result<SearchOptions, String> {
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
mod tests {
    use super::*;

    #[test]
    fn reopening_an_active_drawer_preserves_its_root() {
        let mut state = SearchState::default();
        state.toggle(r"C:\original".into());
        state.running = true;
        state.open = false;
        state.toggle(r"C:\different".into());
        assert!(state.open);
        assert_eq!(state.form.root, r"C:\original");
    }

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
