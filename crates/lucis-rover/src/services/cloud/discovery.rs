use std::sync::{Arc, atomic::AtomicBool};

use crate::services::tasks::{CancelToken, LatestQuery, TaskOutcome, Wake};

use super::{Conn, Tools};

pub(crate) struct Discovery {
    query: LatestQuery<Option<Tools>>,
    wake: Wake,
    tools: Tools,
    error: Option<String>,
    startup: Option<(Vec<Conn>, Arc<AtomicBool>)>,
    closing: bool,
    resume: bool,
}

#[derive(Default)]
pub(crate) struct Update {
    pub notices: Vec<String>,
    pub startup: Option<(Vec<Conn>, Arc<AtomicBool>)>,
}

impl Discovery {
    pub fn new(wake: &Wake) -> Self {
        Self {
            query: LatestQuery::default(),
            wake: wake.clone(),
            tools: Tools::default(),
            error: None,
            startup: None,
            closing: false,
            resume: false,
        }
    }

    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_busy(&self) -> bool {
        self.query.is_busy()
    }

    pub fn startup(&mut self, conns: Vec<Conn>, cancel: Arc<AtomicBool>) -> Result<(), String> {
        if let Some((_, previous)) = self.startup.replace((conns, cancel)) {
            previous.store(true, std::sync::atomic::Ordering::Release);
        }
        let result = self.refresh();
        if result.is_err() {
            self.cancel_startup();
        }
        result
    }

    pub fn refresh(&mut self) -> Result<(), String> {
        self.request_using(true, detect)
    }

    fn request_using(
        &mut self,
        clear_error: bool,
        work: impl FnOnce(&CancelToken) -> Option<Tools> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before checking cloud prerequisites.".into());
        }
        self.resume = false;
        if clear_error {
            self.error = None;
        }
        let result = self
            .query
            .request("cloud-tool-discovery", &self.wake, work)
            .map_err(|error| error.to_string());
        if let Err(error) = &result {
            self.error = Some(error.clone());
        }
        result
    }

    fn cancel_startup(&mut self) {
        if let Some((_, cancel)) = self.startup.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub fn begin_shutdown(&mut self) {
        self.closing = true;
        self.resume |= self.query.is_busy();
        self.cancel_startup();
        self.query.cancel();
    }

    pub fn keep_running(&mut self) {
        self.closing = false;
    }

    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let reports = self.query.poll_outcomes();
        if let Some(report) = reports.current {
            let mut errors = Vec::new();
            let clean_exit = report.exit_error.is_none();
            match report.result {
                Ok(Some(tools)) => {
                    self.tools = tools;
                    if let Some((conns, cancel)) = self.startup.take()
                        && self.tools.ready()
                        && clean_exit
                        && !self.closing
                        && !cancel.load(std::sync::atomic::Ordering::Acquire)
                    {
                        update.startup = Some((
                            conns
                                .into_iter()
                                .filter(|conn| {
                                    conn.automount || super::mounts::left_running(&conn.id)
                                })
                                .collect(),
                            cancel,
                        ));
                    }
                }
                Ok(None) => {
                    self.cancel_startup();
                    errors.push(
                        "Cloud prerequisite discovery stopped without a snapshot. Recheck before connecting."
                            .into(),
                    );
                }
                Err(error) => {
                    self.cancel_startup();
                    errors.push(error.to_string());
                }
            }
            errors.extend(report.exit_error.map(|error| error.to_string()));
            if !errors.is_empty() {
                let error = errors.join("\n");
                self.error = Some(error.clone());
                update.notices.push(error);
            }
        }
        if let Some(report) = reports.retired
            && let Some(error) = retired_error(report)
        {
            self.error = Some(error.clone());
            update.notices.push(error);
        }
        if !self.closing && self.resume {
            self.resume = false;
            if let Err(error) = self.request_using(false, detect) {
                update.notices.push(error);
            }
        }
        update
    }
}

fn detect(cancel: &CancelToken) -> Option<Tools> {
    if cancel.is_cancelled() {
        return None;
    }
    let tools = Tools::detect();
    (!cancel.is_cancelled()).then_some(tools)
}

fn retired_error(outcome: TaskOutcome<Option<Tools>>) -> Option<String> {
    let mut errors = outcome
        .result
        .err()
        .map(|error| error.to_string())
        .into_iter()
        .collect::<Vec<_>>();
    errors.extend(outcome.exit_error.map(|error| error.to_string()));
    (!errors.is_empty()).then(|| {
        format!(
            "An earlier cloud prerequisite read failed:\n{}",
            errors.join("\n")
        )
    })
}

#[cfg(test)]
mod tests;
