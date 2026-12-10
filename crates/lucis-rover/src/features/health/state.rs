//! Feature state and non-rendering logic.

use lucis_rover_storage::{ReadIssue, smart::SmartReport};

pub(crate) struct HealthView {
    pub(super) generation: u64,
    pub(super) disk: u32,
    pub(super) title: String,
    pub(super) report: SmartReport,
    pub(super) diagnostics: Vec<ReadIssue>,
    pub(super) loading: bool,
    pub(super) admin_loading: bool,
    pub(super) admin_done: bool,
    pub(super) error: Option<String>,
}

impl HealthView {
    pub(super) fn loaded(&mut self, disk: u32, result: Result<SmartReport, String>, admin: bool) {
        if self.disk != disk {
            return;
        }
        if admin {
            self.admin_loading = false;
        } else {
            self.loading = false;
        }
        match result {
            Ok(mut report) => {
                // What the drive itself reports wins over Windows' summary.
                if admin {
                    self.report.merge(&report);
                } else {
                    report.merge(&self.report);
                    self.report = report;
                }
                self.admin_done |= admin;
            }
            Err(error) => self.record_error(error),
        }
    }

    pub(super) fn record_error(&mut self, error: String) {
        if let Some(previous) = &mut self.error {
            if previous != &error {
                previous.push('\n');
                previous.push_str(&error);
            }
        } else {
            self.error = Some(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_for_other_disks_do_not_complete_either_pending_read() {
        let mut health = HealthView {
            generation: 1,
            disk: 1,
            title: "Fixture".into(),
            report: SmartReport::default(),
            diagnostics: Vec::new(),
            loading: true,
            admin_loading: true,
            admin_done: false,
            error: None,
        };
        health.loaded(2, Err("wrong disk".into()), true);
        assert!(health.loading && health.admin_loading);
        assert!(health.error.is_none());
        health.loaded(1, Ok(SmartReport::default()), false);
        assert!(!health.loading && health.admin_loading);
        health.loaded(1, Err("administrator read failed".into()), true);
        assert!(!health.admin_loading && !health.admin_done);
        assert_eq!(health.error.as_deref(), Some("administrator read failed"));
    }

    #[test]
    fn native_health_facts_win_regardless_of_read_completion_order() {
        let native = SmartReport {
            temperature_c: Some(35),
            percentage_used: Some(7),
            ..SmartReport::default()
        };
        let admin = SmartReport {
            temperature_c: Some(80),
            percentage_used: Some(20),
            read_errors_total: Some(3),
            ..SmartReport::default()
        };
        for admin_first in [false, true] {
            let mut health = HealthView {
                generation: 1,
                disk: 1,
                title: "Fixture".into(),
                report: SmartReport::default(),
                diagnostics: Vec::new(),
                loading: true,
                admin_loading: true,
                admin_done: false,
                error: None,
            };
            if admin_first {
                health.loaded(1, Ok(admin.clone()), true);
                health.loaded(1, Ok(native.clone()), false);
            } else {
                health.loaded(1, Ok(native.clone()), false);
                health.loaded(1, Ok(admin.clone()), true);
            }
            assert_eq!(health.report.temperature_c, native.temperature_c);
            assert_eq!(health.report.percentage_used, native.percentage_used);
            assert_eq!(health.report.read_errors_total, admin.read_errors_total);
            assert!(!health.loading && !health.admin_loading && health.admin_done);
        }
    }
}
