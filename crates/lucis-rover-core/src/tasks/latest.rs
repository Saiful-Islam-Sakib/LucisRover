use super::{CancelToken, Task, TaskError, Wake, spawn};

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
        let mut update = QueryUpdate {
            value: None,
            retired_error: None,
        };
        if let Some(result) = self.task.as_mut().and_then(Task::try_take) {
            self.task = None;
            if self.accept {
                update.value = Some(result);
            } else if let Err(error) = result {
                update.retired_error = Some(error);
            }
            self.accept = false;
        }
        if let Err(error) = self.start_next() {
            update.value = Some(Err(error));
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
