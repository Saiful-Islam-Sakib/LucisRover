use std::{path::PathBuf, sync::Arc, time::Duration};

use lucis_rover_core::{
    path::display_path,
    tasks::{self, CancelToken, Task, Wake},
};
use lucis_rover_platform::fs::locks::{self, CloseReport, LookupError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub job: u64,
    pub path: PathBuf,
}

struct Reviewed {
    labels: Vec<String>,
    pids: Vec<u32>,
    close: Box<dyn Fn(bool) -> Result<CloseReport, String> + Send + Sync>,
}

impl Reviewed {
    fn native(path: &std::path::Path, cancel: &CancelToken) -> Result<Self, LookupError> {
        let review = locks::review(path, cancel)?;
        Ok(Self {
            labels: review.labels(),
            pids: review.process_ids(),
            close: Box::new(move |force| review.close(force)),
        })
    }
}

enum Read {
    Ready(Reviewed),
    Cancelled,
}

#[derive(Default)]
pub(crate) struct Update {
    pub completed: Option<Request>,
    pub notices: Vec<String>,
    pub failed: bool,
}

#[derive(Default)]
pub(crate) struct Programs {
    request: Option<Request>,
    reading: Option<Task<Result<Read, String>>>,
    closing: Option<Task<Result<CloseReport, String>>>,
    reviewed: Option<Arc<Reviewed>>,
    report: Option<CloseReport>,
    error: Option<String>,
    wake: Option<Wake>,
    visible: bool,
    blocked: bool,
    attempted: bool,
}

impl Programs {
    pub fn request(&self) -> Option<&Request> {
        self.request.as_ref()
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn is_busy(&self) -> bool {
        self.reading.is_some() || self.closing.is_some()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    pub fn labels(&self) -> &[String] {
        self.reviewed.as_ref().map_or(&[], |review| &review.labels)
    }

    pub fn process_ids(&self) -> &[u32] {
        self.reviewed.as_ref().map_or(&[], |review| &review.pids)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn report(&self) -> Option<&CloseReport> {
        self.report.as_ref()
    }

    pub fn reject(&mut self, error: String) {
        if !self.is_busy() {
            self.error = Some(error);
        }
    }

    pub fn reopen(&mut self) -> Result<(), String> {
        if self.request.is_none() {
            return Err("The original program request is unavailable.".into());
        }
        if self.is_reading() {
            return Err(
                "Wait for the cancelled review to exit before reviewing programs again.".into(),
            );
        }
        self.visible = true;
        Ok(())
    }

    pub fn can_confirm(&self) -> bool {
        !self.blocked
            && !self.is_busy()
            && !self.attempted
            && self.error.is_none()
            && self.reviewed.is_some()
            && self.request.is_some()
    }

    fn admit(&self) -> Result<(), String> {
        if self.blocked {
            Err("Closing is waiting for program requests. Choose Keep running before starting another.".into())
        } else if self.is_busy() {
            Err("The original program request has not actually exited. Wait before starting another.".into())
        } else {
            Ok(())
        }
    }

    pub fn review(&mut self, request: Request, wake: &Wake) -> Result<(), String> {
        let target = request.path.clone();
        self.review_using(request, wake, move |cancel| {
            Reviewed::native(&target, cancel)
        })
    }

    fn review_using(
        &mut self,
        request: Request,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Reviewed, LookupError> + Send + 'static,
    ) -> Result<(), String> {
        self.admit()?;
        self.request = Some(request);
        self.visible = true;
        self.attempted = false;
        self.reviewed = None;
        self.report = None;
        self.error = None;
        self.wake = Some(wake.clone());
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = tasks::spawn("lock-holder-review", wake, cancel, move || {
            if worker_cancel.is_cancelled() {
                return Ok(Read::Cancelled);
            }
            match work(&worker_cancel) {
                Ok(review) => Ok(Read::Ready(review)),
                Err(LookupError::Cancelled) => Ok(Read::Cancelled),
                Err(error) => Err(error.to_string()),
            }
        })
        .map_err(|error| error.to_string());
        match task {
            Ok(task) => {
                self.reading = Some(task);
                Ok(())
            }
            Err(error) => {
                let error = format!("Couldn't start program review: {error}");
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub fn confirm(&mut self, force: bool, wake: &Wake) -> Result<(), String> {
        self.admit()?;
        if !self.can_confirm() {
            return Err(
                "Review the current file and programs before confirming another close request."
                    .into(),
            );
        }
        let Some(review) = self.reviewed.clone() else {
            return Err("No verified program snapshot is available.".into());
        };
        self.attempted = true;
        self.wake = Some(wake.clone());
        match tasks::spawn(
            "lock-holder-close",
            wake,
            CancelToken::default(),
            move || (review.close)(force),
        ) {
            Ok(task) => {
                self.closing = Some(task);
                Ok(())
            }
            Err(error) => {
                let error = format!(
                    "The program-close worker did not start: {error}. No close request was made."
                );
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub fn dismiss(&mut self) -> Result<(), String> {
        if self.is_closing() {
            return Err(
                "Accepted program closures are still running; they remain owned until actual exit."
                    .into(),
            );
        }
        self.visible = false;
        self.reviewed = None;
        self.report = None;
        self.error = None;
        if let Some(task) = &self.reading {
            task.cancel();
        } else {
            self.request = None;
        }
        Ok(())
    }

    pub fn block_new(&mut self) {
        self.blocked = true;
    }

    pub fn shutdown(&mut self) {
        self.block_new();
        if let Some(task) = &self.reading {
            task.cancel();
        }
        if !self.is_closing() {
            self.reviewed = None;
            self.visible = false;
        }
    }

    pub fn keep_running(&mut self) {
        self.blocked = false;
    }

    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        if let Some(outcome) = self.reading.as_mut().and_then(Task::try_outcome) {
            self.reading = None;
            let mut errors = Vec::new();
            match outcome.result {
                Ok(Ok(Read::Ready(review))) if self.visible => {
                    self.reviewed = Some(Arc::new(review))
                }
                Ok(Ok(Read::Ready(_) | Read::Cancelled)) => {}
                Ok(Err(error)) => errors.push(error),
                Err(error) => errors.push(error.to_string()),
            }
            if let Some(error) = outcome.exit_error {
                errors.push(error.to_string());
            }
            self.failed(errors, "Program review failed", &mut update);
        }
        if let Some(outcome) = self.closing.as_mut().and_then(Task::try_outcome) {
            self.closing = None;
            let mut errors = Vec::new();
            match outcome.result {
                Ok(Ok(report)) => {
                    if let Some(error) = &report.error {
                        errors.push(error.clone());
                    }
                    self.report = Some(report);
                }
                Ok(Err(error)) => errors.push(error),
                Err(error) => errors.push(format!(
                    "{error}. The close request has no confirmed outcome and may have partial effects; it is not replayed."
                )),
            }
            if let Some(error) = outcome.exit_error {
                errors.push(error.to_string());
            }
            if errors.is_empty() && self.report.is_some() {
                match self.request.clone() {
                    Some(request) => update.completed = Some(request),
                    None => errors.push(
                        "The original request identity is missing; the operation was not retried."
                            .into(),
                    ),
                }
            }
            self.failed(errors, "Program-close request failed", &mut update);
        }
        if self.is_busy()
            && let Some(wake) = &self.wake
        {
            wake.request_after(Duration::from_millis(100));
        }
        update
    }

    fn failed(&mut self, errors: Vec<String>, context: &str, update: &mut Update) {
        if errors.is_empty() {
            return;
        }
        let context = match &self.request {
            Some(request) => format!("{context} for {}", display_path(&request.path)),
            None => format!("{context} without its original request identity"),
        };
        let error = format!("{context}:\n{}", errors.join("\n"));
        self.error = Some(error.clone());
        update.failed = true;
        update.notices.push(error);
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        if self.is_busy() {
            eprintln!(
                "App exit bypassed program-request completion; accepted effects remain unconfirmed and are not replayed."
            );
        }
    }
}

#[cfg(test)]
mod tests;
