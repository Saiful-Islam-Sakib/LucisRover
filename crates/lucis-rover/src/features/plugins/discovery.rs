use super::state::PluginState;
use crate::services::tasks::{CancelToken, LatestQuery, TaskOutcome, Wake};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

#[derive(Clone)]
struct Request {
    root: PathBuf,
    notify: bool,
}

#[derive(Default)]
pub(super) struct Discovery {
    query: LatestQuery<Result<mp::ScanReport, String>>,
    request: Option<Request>,
    resume: Option<Request>,
    error: Option<String>,
}

impl Discovery {
    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

pub(super) struct Update {
    pub(super) changed: bool,
    pub(super) notices: Vec<String>,
}

impl PluginState {
    pub(crate) fn discovery_running(&self) -> bool {
        self.discovery.query.is_busy()
    }

    pub(super) fn scan(
        &mut self,
        root: Option<PathBuf>,
        notify: bool,
        wake: &Wake,
    ) -> Result<(), String> {
        if self.requests_blocked() {
            return Err("Choose Keep running before reloading plugins.".into());
        }
        if self.management_running() {
            return Err("Wait for plugin installation or folder creation before reloading.".into());
        }
        let Some(root) = root else {
            self.discovery.query.cancel();
            self.discovery.request = None;
            self.discovery.resume = None;
            self.discovery.error = None;
            self.accept_scan(Err("Couldn't determine the settings/plugins folder.".into()));
            return Err(self.scan_notice());
        };
        let request = Request { root, notify };
        let root = request.root.clone();
        self.scan_using(request, wake, move |cancel| {
            mp::scan_cancellable(&root, || cancel.is_cancelled())
        })
    }

    fn scan_using(
        &mut self,
        request: Request,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<mp::ScanReport, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.requests_blocked() {
            return Err("Choose Keep running before reloading plugins.".into());
        }
        self.discovery.resume = None;
        self.discovery.request = Some(request);
        match self.discovery.query.request("plugin-discovery", wake, work) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.discovery.request = None;
                let message = format!("Couldn't start plugin discovery: {error}");
                self.discovery.error = Some(message.clone());
                Err(message)
            }
        }
    }

    pub(super) fn close_discovery(&mut self) {
        if let Some(request) = self.discovery.request.take() {
            self.discovery.resume = Some(request);
        }
        self.discovery.query.cancel();
    }

    pub(super) fn suspend_discovery_for_management(&mut self) {
        self.discovery.query.cancel();
        self.discovery.request = None;
        self.discovery.resume = None;
    }

    pub(crate) fn resume_discovery(&mut self, wake: &Wake) -> Result<(), String> {
        if self.requests_blocked() || self.management_running() {
            return Ok(());
        }
        let Some(request) = self.discovery.resume.take() else {
            return Ok(());
        };
        self.scan(Some(request.root), request.notify, wake)
    }

    pub(super) fn refresh_after_management(
        &mut self,
        root: PathBuf,
        wake: &Wake,
    ) -> Result<(), String> {
        if self.requests_blocked() {
            self.discovery.resume = Some(Request {
                root,
                notify: false,
            });
            Ok(())
        } else {
            self.scan(Some(root), false, wake)
        }
    }

    pub(super) fn poll_discovery(&mut self) -> Update {
        let outcome = self.discovery.query.poll_outcomes();
        let mut notices = Vec::new();
        let changed = outcome.current.is_some();
        if let Some(outcome) = outcome.current {
            let notify = self
                .discovery
                .request
                .take()
                .is_some_and(|request| request.notify);
            self.discovery.error = None;
            let result = outcome
                .result
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            self.accept_scan(result);
            if let Some(error) = outcome.exit_error {
                self.discovery.error = Some(error.to_string());
            }
            if notify || self.discovery_error().is_some() {
                notices.push(self.scan_notice());
            }
        }
        if let Some(outcome) = outcome.retired
            && let Some(error) = retired_error(outcome)
        {
            self.discovery.error = Some(error.clone());
            notices.push(error);
        }
        Update { changed, notices }
    }
}

fn retired_error(outcome: TaskOutcome<Result<mp::ScanReport, String>>) -> Option<String> {
    let mut errors = Vec::new();
    match outcome.result {
        Ok(Ok(mut report)) => {
            report.cancelled = false;
            errors.extend(report.diagnostic_text());
        }
        Ok(Err(error)) => errors.push(error),
        Err(error) => errors.push(error.to_string()),
    }
    errors.extend(outcome.exit_error.map(|error| error.to_string()));
    (!errors.is_empty())
        .then(|| format!("An earlier plugin discovery failed:\n{}", errors.join("\n")))
}

#[cfg(test)]
mod tests;
