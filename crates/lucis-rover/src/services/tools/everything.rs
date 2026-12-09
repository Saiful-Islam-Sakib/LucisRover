use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    everything::{Info, ReadStatus},
    services::tasks::{CancelToken, LatestQuery, Wake},
};

const REFRESH: Duration = Duration::from_secs(3);
type Read = Arc<dyn Fn(&CancelToken) -> Result<ReadStatus, String> + Send + Sync>;

pub(crate) struct Status {
    pub info: Option<Info>,
    pub error: Option<String>,
    pub checked: bool,
    wanted: bool,
    checked_at: Option<Instant>,
    query: LatestQuery<Result<ReadStatus, String>>,
    read: Read,
}

impl Default for Status {
    fn default() -> Self {
        Self::with_read(Arc::new(|cancel| {
            crate::everything::read_status(cancel.flag())
        }))
    }
}

impl Status {
    pub(crate) fn with_read(read: Read) -> Self {
        Self {
            info: None,
            error: None,
            checked: false,
            wanted: false,
            checked_at: None,
            query: LatestQuery::default(),
            read,
        }
    }

    pub fn set_wanted(&mut self, wanted: bool, wake: &Wake) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        if !wanted {
            self.cancel();
        }
        wake.request();
    }

    pub fn cancel(&mut self) {
        self.query.cancel();
    }

    pub fn is_running(&self) -> bool {
        self.query.is_busy()
    }

    pub fn poll(&mut self, wake: &Wake, allowed: bool) -> Vec<String> {
        self.poll_at(wake, allowed, Instant::now())
    }

    fn poll_at(&mut self, wake: &Wake, allowed: bool, now: Instant) -> Vec<String> {
        if !allowed || !self.wanted {
            self.cancel();
        }
        let outcomes = self.query.poll_outcomes();
        let mut errors = Vec::new();
        if let Some(outcome) = outcomes.current {
            self.checked_at = Some(now);
            match outcome.result {
                Ok(Ok(ReadStatus::Ready(info))) => {
                    self.info = info;
                    self.checked = true;
                }
                Ok(Ok(ReadStatus::Cancelled)) => {
                    errors.push("Everything inspection stopped before returning a snapshot".into());
                }
                Ok(Err(error)) => errors.push(error),
                Err(error) => errors.push(error.to_string()),
            }
            errors.extend(outcome.exit_error.map(|error| error.to_string()));
            if errors.is_empty() {
                self.error = None;
            }
        }
        if let Some(outcome) = outcomes.retired {
            let mut retired = match outcome.result {
                Ok(Err(error)) => vec![error],
                Err(error) => vec![error.to_string()],
                Ok(Ok(_)) => Vec::new(),
            };
            retired.extend(outcome.exit_error.map(|error| error.to_string()));
            if !retired.is_empty() {
                self.checked_at = Some(now);
                errors.push(format!(
                    "An earlier Everything status check failed:\n{}",
                    retired.join("\n")
                ));
            }
        }
        let mut notices = Vec::new();
        if !errors.is_empty() {
            self.record_error(
                format!("Everything status check failed:\n{}", errors.join("\n")),
                &mut notices,
            );
        }
        if allowed
            && self.wanted
            && !self.query.is_busy()
            && self
                .checked_at
                .is_none_or(|checked| now.duration_since(checked) >= REFRESH)
        {
            let read = self.read.clone();
            if let Err(error) = self
                .query
                .request("everything-status", wake, move |cancel| read(cancel))
            {
                self.checked_at = Some(now);
                self.record_error(
                    format!("Couldn't start Everything status check: {error}"),
                    &mut notices,
                );
            }
        }
        if self.query.is_busy() {
            wake.request_after(Duration::from_millis(100));
        } else if allowed
            && self.wanted
            && let Some(checked) = self.checked_at
        {
            wake.request_after(REFRESH.saturating_sub(now.duration_since(checked)));
        }
        notices
    }

    fn record_error(&mut self, error: String, notices: &mut Vec<String>) {
        if self.error.as_ref() != Some(&error) {
            notices.push(error.clone());
        }
        self.error = Some(error);
    }
}

#[cfg(test)]
mod tests;
