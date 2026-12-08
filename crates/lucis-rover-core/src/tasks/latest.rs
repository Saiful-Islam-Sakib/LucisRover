use super::{CancelToken, Task, TaskError, TaskOutcome, Wake, spawn};

struct Job<T> {
    name: String,
    wake: Wake,
    work: Box<dyn FnOnce(&CancelToken) -> T + Send>,
}

/// Latest-only read queries, never mutating jobs: obsolete values are discarded.
/// Cancelled native I/O retains the sole live slot until actual thread exit.
pub struct LatestQuery<T: Send + 'static> {
    task: Option<Task<T>>,
    next: Option<Job<T>>,
    accept: bool,
}

pub struct QueryUpdate<T> {
    pub value: Option<Result<T, TaskError>>,
    pub retired_error: Option<TaskError>,
}

/// Current read data and independent late failures are retained together.
/// Retired outcomes are diagnostic only; their values must not update the current snapshot.
pub struct QueryOutcomes<T> {
    pub current: Option<TaskOutcome<T>>,
    pub retired: Option<TaskOutcome<T>>,
}

impl<T: Send + 'static> Default for LatestQuery<T> {
    fn default() -> Self {
        Self {
            task: None,
            next: None,
            accept: false,
        }
    }
}

impl<T: Send + 'static> LatestQuery<T> {
    pub fn request(
        &mut self,
        name: impl Into<String>,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> T + Send + 'static,
    ) -> Result<(), TaskError> {
        self.cancel();
        self.next = Some(Job {
            name: name.into(),
            wake: wake.clone(),
            work: Box::new(work),
        });
        self.start_next()
    }

    pub fn cancel(&mut self) {
        if let Some(task) = &self.task {
            task.cancel();
        }
        self.accept = false;
        self.next = None;
    }

    pub fn is_busy(&self) -> bool {
        self.task.is_some() || self.next.is_some()
    }

    pub fn poll(&mut self) -> QueryUpdate<T> {
        let update = self.poll_outcomes();
        QueryUpdate {
            value: update.current.map(TaskOutcome::into_result),
            retired_error: update
                .retired
                .and_then(|outcome| outcome.into_result().err()),
        }
    }

    pub fn poll_outcomes(&mut self) -> QueryOutcomes<T> {
        let mut update = QueryOutcomes {
            current: None,
            retired: None,
        };
        if let Some(outcome) = self.task.as_mut().and_then(Task::try_outcome) {
            self.task = None;
            if self.accept {
                update.current = Some(outcome);
            } else {
                update.retired = Some(outcome);
            }
            self.accept = false;
        }
        if let Err(error) = self.start_next() {
            update.current = Some(TaskOutcome {
                result: Err(error),
                exit_error: None,
            });
        }
        update
    }

    fn start_next(&mut self) -> Result<(), TaskError> {
        if self.task.is_some() {
            return Ok(());
        }
        let Some(Job { name, wake, work }) = self.next.take() else {
            return Ok(());
        };
        let cancel = CancelToken::default();
        let control = cancel.clone();
        self.task = Some(spawn(name, &wake, cancel, move || work(&control))?);
        self.accept = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
