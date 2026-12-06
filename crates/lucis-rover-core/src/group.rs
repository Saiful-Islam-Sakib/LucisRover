//! Grouping for list views (Explorer's "Group by"): every visible item gets a group whose rank
//! orders the groups and whose label is shown as a header.

use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local, NaiveDate};

use crate::entry::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum GroupBy {
    #[default]
    None,
    Type,
    Modified,
    Size,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Group {
    pub rank: u32,
    pub label: String,
}

impl Group {
    fn new(rank: u32, label: impl Into<String>) -> Self {
        Self {
            rank,
            label: label.into(),
        }
    }
}

/// The group `e` belongs to; `today` is the local date used for date buckets.
pub fn group_of(e: &Entry, by: GroupBy, today: NaiveDate) -> Group {
    match by {
        GroupBy::None => Group::new(0, ""),
        GroupBy::Type => {
            if e.is_dir {
                Group::new(0, "Folders")
            } else {
                Group::new(1, e.type_label())
            }
        }
        GroupBy::Modified => date_group(e.modified, today),
        GroupBy::Size => size_group(e),
    }
}

fn date_group(t: Option<SystemTime>, today: NaiveDate) -> Group {
    let Some(t) = t else {
        return Group::new(9, "Unknown date");
    };
    let date = DateTime::<Local>::from(t).date_naive();
    let days = (today - date).num_days();
    let weekday = today.weekday().num_days_from_monday() as i64;
    let same_month = date.year() == today.year() && date.month() == today.month();
    let last_month = {
        let (y, m) = if today.month() == 1 {
            (today.year() - 1, 12)
        } else {
            (today.year(), today.month() - 1)
        };
        date.year() == y && date.month() == m
    };
    let (rank, label) = match days {
        ..0 => (0, "In the future"),
        0 => (1, "Today"),
        1 => (2, "Yesterday"),
        _ if days <= weekday => (3, "Earlier this week"),
        _ if days <= weekday + 7 => (4, "Last week"),
        _ if same_month => (5, "Earlier this month"),
        _ if last_month => (6, "Last month"),
        _ if date.year() == today.year() => (7, "Earlier this year"),
        _ => (8, "A long time ago"),
    };
    Group::new(rank, label)
}

fn size_group(e: &Entry) -> Group {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    let Some(size) = e.size.filter(|_| !e.is_dir) else {
        return Group::new(0, "Folders");
    };
    let (rank, label) = match size {
        0 => (1, "Empty (0 KB)"),
        s if s < 16 * KB => (2, "Tiny (0 – 16 KB)"),
        s if s < MB => (3, "Small (16 KB – 1 MB)"),
        s if s < 128 * MB => (4, "Medium (1 – 128 MB)"),
        s if s < GB => (5, "Large (128 MB – 1 GB)"),
        s if s < 4 * GB => (6, "Huge (1 – 4 GB)"),
        _ => (7, "Gigantic (> 4 GB)"),
    };
    Group::new(rank, label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::path::PathBuf;

    fn entry(is_dir: bool, size: u64, modified: Option<SystemTime>) -> Entry {
        Entry {
            name: "x.txt".into(),
            display_name: "x.txt".into(),
            sort_name: "x.txt".into(),
            extension: if is_dir { String::new() } else { "txt".into() },
            path: PathBuf::from("x.txt"),
            is_dir,
            is_link: false,
            hidden: false,
            system: false,
            readonly: false,
            encrypted: false,
            compressed: false,
            size: (!is_dir).then_some(size),
            modified,
        }
    }

    #[test]
    fn groups() {
        // Thursday.
        let today = NaiveDate::from_ymd_opt(2024, 3, 14).unwrap();
        let on = |m, d| {
            Some(SystemTime::from(
                Local.with_ymd_and_hms(2024, m, d, 12, 0, 0).unwrap(),
            ))
        };
        let date = |m, d| group_of(&entry(false, 1, on(m, d)), GroupBy::Modified, today).label;
        assert_eq!(date(3, 14), "Today");
        assert_eq!(date(3, 13), "Yesterday");
        assert_eq!(date(3, 11), "Earlier this week");
        assert_eq!(date(3, 6), "Last week");
        assert_eq!(date(3, 1), "Earlier this month");
        assert_eq!(date(2, 20), "Last month");
        assert_eq!(date(1, 5), "Earlier this year");

        let size = |s| group_of(&entry(false, s, None), GroupBy::Size, today);
        assert_eq!(size(0).label, "Empty (0 KB)");
        assert!(size(10).rank < size(5 << 20).rank);
        assert_eq!(
            group_of(&entry(true, 0, None), GroupBy::Type, today).label,
            "Folders"
        );
        assert_eq!(
            group_of(&entry(false, 0, None), GroupBy::Type, today).label,
            "TXT File"
        );
    }
}
