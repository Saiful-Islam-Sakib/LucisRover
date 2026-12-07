//! Feature state and non-rendering logic.

use lucis_rover_storage::smart::SmartReport;

pub(crate) struct HealthView {
    pub(super) disk: u32,
    pub(super) title: String,
    pub(super) report: SmartReport,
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
            Ok(report) => {
                // What the drive itself reports wins over Windows' summary.
                self.report.merge(&report);
                self.admin_done |= admin;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_for_other_disks_do_not_complete_either_pending_read() {
        let mut health = HealthView {
            disk: 1,
            title: "Fixture".into(),
            report: SmartReport::default(),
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
}
