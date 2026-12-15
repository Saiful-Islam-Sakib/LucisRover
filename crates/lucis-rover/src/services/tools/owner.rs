use std::sync::mpsc::SyncSender;

use crate::services::tasks::{CancelToken, LatestQuery, Task, TaskError, TaskOutcome, Wake};

use super::{Comp, EverythingStatus, State, management, queries};

#[derive(Clone, Copy)]
pub enum Action {
    Detect,
    CheckUpdates,
    Install(Comp),
    InstallMissing(&'static [Comp]),
    UpdateAll,
    EnableLongPaths,
}

impl Action {
    pub fn mutates(self) -> bool {
        matches!(
            self,
            Self::Install(_) | Self::InstallMissing(_) | Self::UpdateAll | Self::EnableLongPaths
        )
    }
}

pub struct Components {
    pub state: State,
    pub everything_status: EverythingStatus,
    wake: Wake,
    query: LatestQuery<queries::Report>,
    request: Option<queries::Kind>,
    resume: Option<queries::Kind>,
    management: management::Management,
    closing: bool,
}

#[derive(Default)]
pub struct Update {
    pub notices: Vec<String>,
    pub failed_installation: bool,
    pub installation_completed: bool,
    pub long_paths_changed: bool,
}

impl Components {
    pub fn new(wake: &Wake) -> Self {
        Self {
            state: State::default(),
            everything_status: EverythingStatus::default(),
            wake: wake.clone(),
            query: LatestQuery::default(),
            request: None,
            resume: None,
            management: management::Management::default(),
            closing: false,
        }
    }

    pub fn installing(&self) -> bool {
        self.management.is_busy()
    }

    pub fn reads_running(&self) -> bool {
        self.query.is_busy() || self.everything_status.is_running()
    }

    pub fn request_everything_status(&mut self, wanted: bool) {
        self.everything_status.set_wanted(wanted, &self.wake);
    }

    pub fn refresh_long_paths(&mut self) -> Result<(), String> {
        self.read(queries::Kind::LongPaths)
    }

    pub fn action(&mut self, action: Action) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before starting another component request.".into());
        }
        if self.installing() {
            return Err("Wait for the accepted component installation to finish.".into());
        }
        let kind = match action {
            Action::Detect => return self.read(queries::Kind::Detect),
            Action::CheckUpdates => return self.read(queries::Kind::Updates),
            Action::Install(comp) => management::Kind::Install(comp),
            Action::InstallMissing(comps) => management::Kind::InstallMissing(comps),
            Action::UpdateAll => management::Kind::UpdateAll,
            Action::EnableLongPaths => management::Kind::LongPaths,
        };
        self.management
            .enqueue(management::Request::new(kind, &self.state));
        self.query.cancel();
        self.everything_status.cancel();
        self.request = None;
        self.resume = Some(queries::Kind::Detect);
        self.state.message = None;
        self.state.installation_result = None;
        self.sync_busy();
        Ok(())
    }

    fn read(&mut self, kind: queries::Kind) -> Result<(), String> {
        self.read_using(kind, true, move |cancel| kind.perform(cancel))
    }

    fn read_using(
        &mut self,
        kind: queries::Kind,
        clear_message: bool,
        work: impl FnOnce(&CancelToken) -> queries::Report + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before checking components.".into());
        }
        if self.installing() {
            return Err("Wait for component installation before checking components.".into());
        }
        if kind != queries::Kind::LongPaths {
            self.state.detection_requested = true;
        }
        self.resume = None;
        self.request = Some(kind);
        if clear_message {
            self.state.message = None;
        }
        let result = self
            .query
            .request("component-query", &self.wake, work)
            .map_err(|error| error.to_string());
        if let Err(error) = &result {
            self.request = None;
            self.state.message = Some(Err(error.clone()));
        }
        self.sync_busy();
        result
    }

    pub fn begin_shutdown(&mut self) {
        self.closing = true;
        if let Some(request) = self.request.take() {
            self.resume = Some(request);
        }
        self.query.cancel();
        self.everything_status.cancel();
        self.sync_busy();
    }

    pub fn keep_running(&mut self) {
        self.closing = false;
        self.sync_busy();
    }

    pub fn poll(&mut self) -> Update {
        let mut update = self.poll_using(management::spawn);
        if !self.closing
            && !self.installing()
            && let Some(kind) = self.resume.take()
            && let Err(error) = self.read_using(kind, false, move |cancel| kind.perform(cancel))
        {
            update.notices.push(error);
        }
        update
    }

    fn poll_using(
        &mut self,
        spawn: impl FnOnce(
            management::Request,
            SyncSender<management::Receipt>,
            &Wake,
        ) -> Result<Task<management::Completion>, TaskError>,
    ) -> Update {
        let mut update = Update::default();
        let allow_status = !self.closing && !self.installing();
        update
            .notices
            .extend(self.everything_status.poll(&self.wake, allow_status));
        let reports = self.query.poll_outcomes();
        if let Some(report) = reports.current {
            let kind = self.request.take();
            let mut errors = Vec::new();
            match report.result {
                Ok(report) if !report.cancelled => {
                    if let Some(info) = report.info {
                        self.state.apply_detection(info);
                    }
                    if let Some(status) = report.windows_search {
                        self.state.windows_search = Some(status);
                    }
                    if let Some(setting) = report.long_paths {
                        if let Err(error) = &setting
                            && kind == Some(queries::Kind::LongPaths)
                        {
                            errors.push(error.clone());
                        }
                        self.state.long_paths = Some(setting);
                        update.long_paths_changed = true;
                    }
                    if let Some(check) = report.check {
                        let message = self.state.apply_check(check);
                        if let Err(error) = &message {
                            errors.push(error.clone());
                        }
                        self.state.message = Some(message);
                    }
                }
                Ok(_) => errors.push(
                    "The component query stopped before returning a snapshot. Check again.".into(),
                ),
                Err(error) => errors.push(error.to_string()),
            }
            errors.extend(report.exit_error.map(|error| error.to_string()));
            if !errors.is_empty() {
                let error = errors.join("\n");
                self.state.message = Some(Err(error.clone()));
                update.notices.push(error);
            }
        }
        if let Some(report) = reports.retired
            && let Some(error) = retired_error(report)
        {
            self.state.message = Some(Err(error.clone()));
            update.notices.push(error);
        }
        let reads_running = self.reads_running();
        if let Some(completed) =
            self.management
                .poll_using(&mut self.state, reads_running, &self.wake, spawn)
        {
            update.installation_completed = true;
            update.failed_installation = completed.failed;
            update.notices.push(completed.notice);
            self.resume = Some(queries::Kind::Detect);
        }
        self.sync_busy();
        update
    }

    fn sync_busy(&mut self) {
        self.state.requests_blocked = self.closing;
        self.state.busy = self.management.label(self.reads_running()).or_else(|| {
            self.request
                .map(|kind| kind.label().to_owned())
                .or_else(|| {
                    self.query
                        .is_busy()
                        .then(|| "Stopping earlier component checks…".to_owned())
                })
        });
    }
}

fn retired_error(outcome: TaskOutcome<queries::Report>) -> Option<String> {
    let mut errors = match outcome.result {
        Ok(report) => report.diagnostics(),
        Err(error) => vec![error.to_string()],
    };
    errors.extend(outcome.exit_error.map(|error| error.to_string()));
    (!errors.is_empty())
        .then(|| format!("An earlier component query failed:\n{}", errors.join("\n")))
}

#[cfg(test)]
mod tests;
