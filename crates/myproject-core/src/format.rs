//! Byte-count and timestamp formatting. The display style is a process-wide preference so every
//! view (lists, dialogs, tooltips) follows the user's choice without passing it around.

use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::SystemTime,
};

use chrono::{DateTime, Datelike, Local};

/// How byte counts are labelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SizeUnits {
    /// 1024-based, labelled KB/MB like Windows Explorer.
    #[default]
    Windows,
    /// 1024-based, labelled KiB/MiB (IEC).
    Iec,
    /// 1000-based, labelled kB/MB (SI, like most Linux desktops and disk vendors).
    Decimal,
}

/// How timestamps are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DateStyle {
    /// `2024-03-14 10:42`.
    #[default]
    Absolute,
    /// `Today, 10:42`, `Yesterday, 09:15`, `Monday, 18:00`, `Mar 14, 10:42`.
    Relative,
}

static SIZE_UNITS: AtomicU8 = AtomicU8::new(0);
static DATE_STYLE: AtomicU8 = AtomicU8::new(0);

pub fn set_size_units(units: SizeUnits) {
    SIZE_UNITS.store(units as u8, Ordering::Relaxed);
}

pub fn size_units() -> SizeUnits {
    match SIZE_UNITS.load(Ordering::Relaxed) {
        1 => SizeUnits::Iec,
        2 => SizeUnits::Decimal,
        _ => SizeUnits::Windows,
    }
}

pub fn set_date_style(style: DateStyle) {
    DATE_STYLE.store(style as u8, Ordering::Relaxed);
}

pub fn date_style() -> DateStyle {
    match DATE_STYLE.load(Ordering::Relaxed) {
        1 => DateStyle::Relative,
        _ => DateStyle::Absolute,
    }
}

/// Formats a byte count in the user's preferred units.
pub fn format_size(bytes: u64) -> String {
    format_size_with(bytes, size_units())
}

pub fn format_size_with(bytes: u64, units: SizeUnits) -> String {
    let (base, names): (f64, [&str; 6]) = match units {
        SizeUnits::Windows => (1024.0, ["KB", "MB", "GB", "TB", "PB", "EB"]),
        SizeUnits::Iec => (1024.0, ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]),
        SizeUnits::Decimal => (1000.0, ["kB", "MB", "GB", "TB", "PB", "EB"]),
    };
    if (bytes as f64) < base {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / base;
    let mut unit = 0;
    while value >= base && unit < names.len() - 1 {
        value /= base;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", names[unit])
    } else {
        format!("{value:.0} {}", names[unit])
    }
}

/// Formats a timestamp in the user's preferred style and local time.
pub fn format_time(t: SystemTime) -> String {
    format_time_with(t, date_style(), Local::now())
}

pub fn format_time_with(t: SystemTime, style: DateStyle, now: DateTime<Local>) -> String {
    let t = DateTime::<Local>::from(t);
    if style == DateStyle::Absolute || t > now {
        return t.format("%Y-%m-%d %H:%M").to_string();
    }
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("Today, %H:%M").to_string(),
        1 => t.format("Yesterday, %H:%M").to_string(),
        2..=6 => t.format("%A, %H:%M").to_string(),
        _ if t.year() == now.year() => t.format("%b %-d, %H:%M").to_string(),
        _ => t.format("%Y-%m-%d").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn sizes() {
        let w = |b| format_size_with(b, SizeUnits::Windows);
        assert_eq!(w(0), "0 B");
        assert_eq!(w(1023), "1023 B");
        assert_eq!(w(1536), "1.5 KB");
        assert_eq!(w(50 * 1024 * 1024), "50 MB");
        assert_eq!(w(3 * 1024u64.pow(4)), "3.0 TB");
        assert_eq!(format_size_with(1536, SizeUnits::Iec), "1.5 KiB");
        assert_eq!(format_size_with(1500, SizeUnits::Decimal), "1.5 kB");
        assert_eq!(format_size_with(999, SizeUnits::Decimal), "999 B");
    }

    #[test]
    fn relative_dates() {
        let now = Local.with_ymd_and_hms(2024, 3, 14, 12, 0, 0).unwrap();
        let at = |y, m, d, h| SystemTime::from(Local.with_ymd_and_hms(y, m, d, h, 5, 0).unwrap());
        let rel = |t| format_time_with(t, DateStyle::Relative, now);
        assert_eq!(rel(at(2024, 3, 14, 9)), "Today, 09:05");
        assert_eq!(rel(at(2024, 3, 13, 23)), "Yesterday, 23:05");
        assert_eq!(rel(at(2024, 3, 11, 8)), "Monday, 08:05");
        assert_eq!(rel(at(2024, 1, 2, 8)), "Jan 2, 08:05");
        assert_eq!(rel(at(2023, 12, 30, 8)), "2023-12-30");
        assert_eq!(
            format_time_with(at(2024, 3, 14, 9), DateStyle::Absolute, now),
            "2024-03-14 09:05"
        );
    }
}
