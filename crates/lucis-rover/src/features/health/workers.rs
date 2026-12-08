use super::state::HealthView;
use crate::services::tasks::{self, CancelToken, LatestQuery, Task, Wake};
use lucis_rover_storage::{
    helper::{HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest},
    smart::SmartReport,
};

struct NativeReport {
    generation: u64,
    result: Result<SmartReport, String>,
}

struct AdministratorRead {
    generation: u64,
    disk: u32,
    title: String,
    task: Task<crate::winhelper::Completion<SmartReport>>,
}

#[derive(Default)]
pub(crate) struct Health {
    pub(super) window: Option<HealthView>,
    query: LatestQuery<NativeReport>,
    administrator: Option<AdministratorRead>,
    generation: u64,
    closing: bool,
    resume_read: bool,
}

#[derive(Default)]
pub(super) struct Update {
    pub(super) notices: Vec<String>,
    pub(super) administrator_failed: bool,
}

impl Health {
    pub(crate) fn open(&mut self, disk: u32, title: String, wake: &Wake) -> Result<(), String> {
        self.open_using(disk, title, wake, native_report)
    }

    fn open_using(
        &mut self,
        disk: u32,
        title: String,
        wake: &Wake,
        work: impl FnOnce(u32, &CancelToken) -> Result<SmartReport, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before opening another drive-health request.".into());
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or("No more drive-health request identities are available.")?;
        self.window = Some(HealthView {
            generation: self.generation,
            disk,
            title,
            report: SmartReport::default(),
            loading: true,
            admin_loading: false,
            admin_done: false,
            error: None,
        });
        self.reload_native_using(wake, work)
    }

    pub(super) fn refresh(&mut self, wake: &Wake) -> Result<(), String> {
        let window = self.window.as_ref().ok_or("Open drive health first.")?;
        let (disk, title, administrator) = (window.disk, window.title.clone(), window.admin_done);
        self.open(disk, title, wake)?;
        if administrator {
            self.read_administrator(wake)?;
        }
        Ok(())
    }

    pub(crate) fn reload_native(&mut self, wake: &Wake) -> Result<(), String> {
        self.reload_native_using(wake, native_report)
    }

    fn reload_native_using(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(u32, &CancelToken) -> Result<SmartReport, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before refreshing drive health.".into());
        }
        let window = self.window.as_mut().ok_or("Open drive health first.")?;
        let (generation, disk) = (window.generation, window.disk);
        window.loading = true;
        if let Err(error) = self.query.request("drive-health", wake, move |cancel| {
            let result = if cancel.is_cancelled() {
                Err("Drive-health discovery was cancelled.".into())
            } else {
                work(disk, cancel)
            };
            NativeReport { generation, result }
        }) {
            let message = error.to_string();
            window.loaded(disk, Err(message.clone()), false);
            return Err(message);
        }
        Ok(())
    }

    pub(super) fn read_administrator(&mut self, wake: &Wake) -> Result<(), String> {
        self.start_administrator_using(wake, administrator_report)
    }

    #[cfg(test)]
    fn read_administrator_using(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(u32) -> Result<SmartReport, String> + Send + 'static,
    ) -> Result<(), String> {
        self.start_administrator_using(wake, move |disk| {
            crate::winhelper::Completion::new(work(disk))
        })
    }

    fn start_administrator_using(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(u32) -> crate::winhelper::Completion<SmartReport> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err(
                "Closing is waiting for drive-health requests. Choose Keep running before asking for administrator access.".into(),
            );
        }
        if self.administrator_running() {
            return Err("Wait for the previous administrator health read to finish.".into());
        }
        let window = self.window.as_ref().ok_or("Open drive health first.")?;
        let (generation, disk, title) = (window.generation, window.disk, window.title.clone());
        let cancel = CancelToken::default();
        let control = cancel.clone();
        let task = tasks::spawn("administrator-drive-health", wake, cancel, move || {
            if control.is_cancelled() {
                crate::winhelper::Completion::new(Err(
                    "Administrator health read was cancelled before dispatch.".into(),
                ))
            } else {
                work(disk)
            }
        })
        .map_err(|error| error.to_string())?;
        self.administrator = Some(AdministratorRead {
            generation,
            disk,
            title,
            task,
        });
        if let Some(window) = &mut self.window {
            window.admin_loading = true;
        }
        Ok(())
    }

    pub(crate) fn native_running(&self) -> bool {
        self.query.is_busy()
    }

    pub(crate) fn administrator_running(&self) -> bool {
        self.administrator.is_some()
    }

    pub(crate) fn block_new(&mut self) {
        self.closing = true;
    }

    pub(crate) fn cancel_reads(&mut self) {
        self.resume_read |=
            self.native_running() && self.window.as_ref().is_some_and(|window| window.loading);
        self.query.cancel();
    }

    pub(crate) fn resume_reads(&mut self) -> bool {
        self.closing = false;
        std::mem::take(&mut self.resume_read) && self.window.is_some()
    }

    pub(super) fn close_window(&mut self) {
        self.window = None;
        self.query.cancel();
        self.resume_read = false;
    }

    pub(super) fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let native = self.query.poll();
        if let Some(error) = native.retired_error {
            update
                .notices
                .push(format!("A retired drive-health request failed: {error}"));
        }
        if let Some(result) = native.value {
            match result {
                Ok(report) => {
                    if let Some(window) = &mut self.window
                        && window.generation == report.generation
                    {
                        if let Err(error) = &report.result {
                            update.notices.push(format!("{}: {error}", window.title));
                        }
                        window.loaded(window.disk, report.result, false);
                    }
                }
                Err(error) => {
                    let message = error.to_string();
                    if let Some(window) = &mut self.window {
                        window.loaded(window.disk, Err(message.clone()), false);
                    }
                    update.notices.push(message);
                }
            }
        }
        self.poll_administrator(&mut update);
        update
    }

    fn poll_administrator(&mut self, update: &mut Update) {
        let Some(outcome) = self
            .administrator
            .as_mut()
            .and_then(|read| read.task.try_outcome())
        else {
            return;
        };
        let Some(read) = self.administrator.take() else {
            return;
        };
        let completion = outcome
            .result
            .unwrap_or_else(|error| crate::winhelper::Completion::new(Err(error.to_string())));
        let result = completion.result;
        let confirmed = result.is_ok();
        let failed = !confirmed || completion.exit_error.is_some() || outcome.exit_error.is_some();
        let mut errors: Vec<_> = result.as_ref().err().cloned().into_iter().collect();
        errors.extend(completion.exit_error);
        errors.extend(outcome.exit_error.map(|error| error.to_string()));
        let current = self
            .window
            .as_mut()
            .filter(|window| window.generation == read.generation);
        if let Some(window) = current {
            if let Ok(report) = result {
                window.loaded(read.disk, Ok(report), true);
            } else {
                window.admin_loading = false;
            }
            for error in &errors {
                window.record_error(error.clone());
            }
        } else if confirmed {
            update.notices.push(format!(
                "Administrator health read finished for {}. Its window was closed or refreshed, so the old report wasn't applied.",
                read.title
            ));
        }
        for error in errors {
            update.notices.push(format!(
                "Administrator drive-health request for {}: {error}",
                read.title
            ));
        }
        update.administrator_failed |= failed;
    }
}

fn native_report(disk: u32, _: &CancelToken) -> Result<SmartReport, String> {
    Ok(crate::winstorage::drive_health(disk))
}

fn administrator_report(disk: u32) -> crate::winhelper::Completion<SmartReport> {
    let completion = crate::winhelper::perform_detailed(HelperRequest {
        version: HELPER_PROTOCOL_VERSION,
        action: HelperAction::ReadDriveHealth { disk_number: disk },
    });
    let result = completion.result.and_then(|json| {
        serde_json::from_str(&json)
            .map_err(|error| format!("The helper sent an unreadable health answer: {error}"))
    });
    crate::winhelper::Completion {
        result,
        exit_error: completion.exit_error,
    }
}

#[cfg(test)]
mod tests;
