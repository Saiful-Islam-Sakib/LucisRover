//! Drive health details ("SMART"): one model filled from the NVMe health log (readable without
//! admin rights) and from Windows' storage reliability counters (admin only, any bus).

use serde::{Deserialize, Serialize};

/// Everything known about a drive's wear and errors. `None` means the drive didn't say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SmartReport {
    /// NVMe critical-warning bits (0 = fine).
    pub critical_warning: Option<u8>,
    pub temperature_c: Option<i32>,
    pub temperature_max_c: Option<i32>,
    /// The drive's own warning / critical temperature limits.
    pub temperature_warning_c: Option<i32>,
    pub temperature_critical_c: Option<i32>,
    /// Remaining spare blocks, percent, and the level at which the drive warns.
    pub available_spare: Option<u8>,
    pub spare_threshold: Option<u8>,
    /// Estimated life used, percent (can pass 100).
    pub percentage_used: Option<u8>,
    pub bytes_read: Option<u64>,
    pub bytes_written: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
    pub error_log_entries: Option<u64>,
    pub minutes_over_warning_temp: Option<u64>,
    pub minutes_over_critical_temp: Option<u64>,
    pub read_errors_total: Option<u64>,
    pub read_errors_uncorrected: Option<u64>,
    pub write_errors_total: Option<u64>,
    pub write_errors_uncorrected: Option<u64>,
    pub start_stop_cycles: Option<u64>,
    pub load_unload_cycles: Option<u64>,
}

/// `Get-StorageReliabilityCounter` output (`MSFT_StorageReliabilityCounter`), as JSON.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ReliabilityCounters {
    pub temperature: Option<u64>,
    pub temperature_max: Option<u64>,
    pub wear: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub read_errors_total: Option<u64>,
    pub read_errors_uncorrected: Option<u64>,
    pub write_errors_total: Option<u64>,
    pub write_errors_uncorrected: Option<u64>,
    pub start_stop_cycle_count: Option<u64>,
    pub load_unload_cycle_count: Option<u64>,
}

impl From<ReliabilityCounters> for SmartReport {
    fn from(c: ReliabilityCounters) -> Self {
        // 0 means "not reported" for temperatures.
        let temp = |t: Option<u64>| t.filter(|&t| t > 0 && t < 200).map(|t| t as i32);
        Self {
            temperature_c: temp(c.temperature),
            temperature_max_c: temp(c.temperature_max),
            percentage_used: c.wear.map(|w| w.min(255) as u8),
            power_on_hours: c.power_on_hours,
            read_errors_total: c.read_errors_total,
            read_errors_uncorrected: c.read_errors_uncorrected,
            write_errors_total: c.write_errors_total,
            write_errors_uncorrected: c.write_errors_uncorrected,
            start_stop_cycles: c.start_stop_cycle_count,
            load_unload_cycles: c.load_unload_cycle_count,
            ..Self::default()
        }
    }
}

/// How a value should be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Bad,
}

/// One line of the health table: label, value, and whether it's a concern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub value: String,
    pub level: Level,
}

fn le(bytes: &[u8], at: usize, len: usize) -> u128 {
    bytes[at..at + len]
        .iter()
        .rev()
        .fold(0u128, |acc, &b| (acc << 8) | u128::from(b))
}

fn count(v: u128) -> u64 {
    u64::try_from(v).unwrap_or(u64::MAX)
}

impl SmartReport {
    /// Parses the 512-byte NVMe "SMART / Health Information" log page (log id 2).
    pub fn from_nvme_log(log: &[u8]) -> Option<Self> {
        if log.len() < 200 {
            return None;
        }
        let kelvin = le(log, 1, 2) as i32;
        // Data units are thousands of 512-byte blocks.
        let units = |at| count(le(log, at, 16).saturating_mul(512_000));
        Some(Self {
            critical_warning: Some(log[0]),
            temperature_c: (kelvin > 0).then_some(kelvin - 273),
            available_spare: Some(log[3]),
            spare_threshold: Some(log[4]),
            percentage_used: Some(log[5]),
            bytes_read: Some(units(32)),
            bytes_written: Some(units(48)),
            power_cycles: Some(count(le(log, 112, 16))),
            power_on_hours: Some(count(le(log, 128, 16))),
            unsafe_shutdowns: Some(count(le(log, 144, 16))),
            media_errors: Some(count(le(log, 160, 16))),
            error_log_entries: Some(count(le(log, 176, 16))),
            minutes_over_warning_temp: Some(count(le(log, 192, 4))),
            minutes_over_critical_temp: Some(count(le(log, 196, 4))),
            ..Self::default()
        })
    }

    /// Fills the fields this report doesn't have from `other`.
    pub fn merge(&mut self, other: &Self) {
        macro_rules! fill {
            ($($f:ident),*) => { $( if self.$f.is_none() { self.$f = other.$f; } )* };
        }
        fill!(
            critical_warning,
            temperature_c,
            temperature_max_c,
            temperature_warning_c,
            temperature_critical_c,
            available_spare,
            spare_threshold,
            percentage_used,
            bytes_read,
            bytes_written,
            power_on_hours,
            power_cycles,
            unsafe_shutdowns,
            media_errors,
            error_log_entries,
            minutes_over_warning_temp,
            minutes_over_critical_temp,
            read_errors_total,
            read_errors_uncorrected,
            write_errors_total,
            write_errors_uncorrected,
            start_stop_cycles,
            load_unload_cycles
        );
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A one-line verdict and how worrying it is.
    pub fn verdict(&self) -> (String, Level) {
        if let Some(w) = self.critical_warning.filter(|&w| w != 0) {
            let mut why = Vec::new();
            if w & 0x01 != 0 {
                why.push("spare space is running out");
            }
            if w & 0x02 != 0 {
                why.push("temperature is out of range");
            }
            if w & 0x04 != 0 {
                why.push("reliability is degraded");
            }
            if w & 0x08 != 0 {
                why.push("it has switched to read-only");
            }
            if w & 0x10 != 0 {
                why.push("the power-loss backup has failed");
            }
            return (
                format!(
                    "The drive reports a problem: {}. Back up now.",
                    why.join(", ")
                ),
                Level::Bad,
            );
        }
        if self.media_errors.is_some_and(|n| n > 0)
            || self.read_errors_uncorrected.is_some_and(|n| n > 0)
            || self.write_errors_uncorrected.is_some_and(|n| n > 0)
        {
            return (
                "Some data couldn't be read or written correctly. Back up and keep an eye on it."
                    .into(),
                Level::Warning,
            );
        }
        if self.percentage_used.is_some_and(|p| p >= 90) {
            return (
                "Close to its rated write endurance. Plan a replacement.".into(),
                Level::Warning,
            );
        }
        ("No problems reported.".into(), Level::Normal)
    }

    /// The table shown in the drive-health window, in a fixed order, only known values.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut push = |label, value: Option<String>, level| {
            if let Some(value) = value {
                rows.push(Row {
                    label,
                    value,
                    level,
                });
            }
        };
        let hot = |t: i32| match (self.temperature_critical_c, self.temperature_warning_c) {
            (Some(c), _) if t >= c => Level::Bad,
            (_, Some(w)) if t >= w => Level::Warning,
            (None, None) if t >= 70 => Level::Warning,
            _ => Level::Normal,
        };
        push(
            "Temperature",
            self.temperature_c.map(|t| format!("{t} °C")),
            self.temperature_c.map_or(Level::Normal, hot),
        );
        push(
            "Highest temperature",
            self.temperature_max_c.map(|t| format!("{t} °C")),
            self.temperature_max_c.map_or(Level::Normal, hot),
        );
        push(
            "Temperature limits",
            match (self.temperature_warning_c, self.temperature_critical_c) {
                (Some(w), Some(c)) => Some(format!("warns at {w} °C, critical at {c} °C")),
                (Some(w), None) => Some(format!("warns at {w} °C")),
                (None, Some(c)) => Some(format!("critical at {c} °C")),
                (None, None) => None,
            },
            Level::Normal,
        );
        push(
            "Life used",
            self.percentage_used.map(|p| format!("{p}%")),
            match self.percentage_used {
                Some(p) if p >= 100 => Level::Bad,
                Some(p) if p >= 90 => Level::Warning,
                _ => Level::Normal,
            },
        );
        push(
            "Spare space left",
            self.available_spare.map(|s| match self.spare_threshold {
                Some(t) => format!("{s}% (warns below {t}%)"),
                None => format!("{s}%"),
            }),
            match (self.available_spare, self.spare_threshold) {
                (Some(s), Some(t)) if s < t => Level::Bad,
                (Some(s), Some(t)) if s < t.saturating_add(10) => Level::Warning,
                _ => Level::Normal,
            },
        );
        push(
            "Powered on",
            self.power_on_hours.map(hours_text),
            Level::Normal,
        );
        push("Power cycles", self.power_cycles.map(group), Level::Normal);
        push(
            "Unexpected power losses",
            self.unsafe_shutdowns.map(group),
            Level::Normal,
        );
        push("Data read", self.bytes_read.map(tb_text), Level::Normal);
        push(
            "Data written",
            self.bytes_written.map(tb_text),
            Level::Normal,
        );
        let bad_if_any = |n: Option<u64>| {
            if n.is_some_and(|n| n > 0) {
                Level::Warning
            } else {
                Level::Normal
            }
        };
        push(
            "Media errors",
            self.media_errors.map(group),
            bad_if_any(self.media_errors),
        );
        push(
            "Error log entries",
            self.error_log_entries.map(group),
            Level::Normal,
        );
        push(
            "Uncorrected read errors",
            self.read_errors_uncorrected.map(group),
            bad_if_any(self.read_errors_uncorrected),
        );
        push(
            "Corrected read errors",
            self.read_errors_total
                .map(|t| group(t.saturating_sub(self.read_errors_uncorrected.unwrap_or(0)))),
            Level::Normal,
        );
        push(
            "Uncorrected write errors",
            self.write_errors_uncorrected.map(group),
            bad_if_any(self.write_errors_uncorrected),
        );
        push(
            "Corrected write errors",
            self.write_errors_total
                .map(|t| group(t.saturating_sub(self.write_errors_uncorrected.unwrap_or(0)))),
            Level::Normal,
        );
        push(
            "Start/stop cycles",
            self.start_stop_cycles.map(group),
            Level::Normal,
        );
        push(
            "Head load/unload cycles",
            self.load_unload_cycles.map(group),
            Level::Normal,
        );
        push(
            "Time above warning temperature",
            self.minutes_over_warning_temp
                .filter(|&m| m > 0)
                .map(|m| format!("{} min", group(m))),
            Level::Warning,
        );
        push(
            "Time above critical temperature",
            self.minutes_over_critical_temp
                .filter(|&m| m > 0)
                .map(|m| format!("{} min", group(m))),
            Level::Bad,
        );
        rows
    }
}

/// 1234567 → "1,234,567".
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn hours_text(h: u64) -> String {
    let days = h / 24;
    if days >= 365 {
        format!("{} h (about {:.1} years)", group(h), h as f64 / 8766.0)
    } else if days > 0 {
        format!("{} h ({days} days)", group(h))
    } else {
        format!("{h} h")
    }
}

fn tb_text(bytes: u64) -> String {
    const TB: f64 = 1e12;
    const GB: f64 = 1e9;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else {
        format!("{:.1} GB", b / GB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_log() -> Vec<u8> {
        let mut log = vec![0u8; 512];
        log[1..3].copy_from_slice(&334u16.to_le_bytes()); // 61 °C
        log[3] = 100;
        log[4] = 10;
        log[5] = 18;
        log[32..40].copy_from_slice(&2_000_000u64.to_le_bytes());
        log[48..56].copy_from_slice(&1_000u64.to_le_bytes());
        log[112..120].copy_from_slice(&1_500u64.to_le_bytes());
        log[128..136].copy_from_slice(&9_000u64.to_le_bytes());
        log[144..152].copy_from_slice(&42u64.to_le_bytes());
        log
    }

    #[test]
    fn parses_the_nvme_health_log() {
        let r = SmartReport::from_nvme_log(&sample_log()).unwrap();
        assert_eq!(r.temperature_c, Some(61));
        assert_eq!(r.available_spare, Some(100));
        assert_eq!(r.percentage_used, Some(18));
        assert_eq!(r.bytes_read, Some(2_000_000 * 512_000));
        assert_eq!(r.bytes_written, Some(512_000_000));
        assert_eq!(r.power_on_hours, Some(9_000));
        assert_eq!(r.unsafe_shutdowns, Some(42));
        assert_eq!(r.verdict().1, Level::Normal);
        let rows = r.rows();
        assert!(
            rows.iter()
                .any(|r| r.label == "Powered on" && r.value.contains("1.0 years"))
        );
        assert!(
            rows.iter()
                .any(|r| r.label == "Data read" && r.value == "1.02 TB")
        );
        assert!(rows.iter().all(|r| r.level == Level::Normal));
        assert!(SmartReport::from_nvme_log(&[0; 10]).is_none());
    }

    #[test]
    fn warnings_and_merging() {
        let mut log = sample_log();
        log[0] = 0x01 | 0x08;
        log[3] = 5;
        let mut r = SmartReport::from_nvme_log(&log).unwrap();
        let (text, level) = r.verdict();
        assert_eq!(level, Level::Bad);
        assert!(text.contains("spare space") && text.contains("read-only"));
        assert!(
            r.rows()
                .iter()
                .any(|row| row.label == "Spare space left" && row.level == Level::Bad)
        );
        let admin = SmartReport {
            temperature_c: Some(99),
            load_unload_cycles: Some(7),
            ..SmartReport::default()
        };
        r.merge(&admin);
        assert_eq!(r.temperature_c, Some(61));
        assert_eq!(r.load_unload_cycles, Some(7));
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn reliability_counters_from_powershell_json() {
        let json = r#"{"Temperature":0,"TemperatureMax":48,"Wear":3,"PowerOnHours":120,"ReadErrorsUncorrected":null,"LoadUnloadCycleCount":55}"#;
        let c: ReliabilityCounters = serde_json::from_str(json).unwrap();
        let r = SmartReport::from(c);
        assert_eq!(r.temperature_c, None);
        assert_eq!(r.temperature_max_c, Some(48));
        assert_eq!(r.percentage_used, Some(3));
        assert_eq!(r.read_errors_uncorrected, None);
        assert_eq!(r.load_unload_cycles, Some(55));
    }
}
