use lucis_rover_core::tasks::{self, CancelToken, Task, TaskError, Wake};
use lucis_rover_ops::du;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
};

pub(super) struct Request {
    pub(super) path: PathBuf,
    pub(super) cancel: CancelToken,
}

pub(super) struct Size {
    pub(super) request: Arc<Request>,
    pub(super) bytes: Option<u64>,
}

pub(super) struct Worker {
    task: Task<()>,
    requests: Sender<Vec<Arc<Request>>>,
    results: Receiver<Size>,
    stopping: bool,
}

impl Worker {
    pub(super) fn start(wake: &Wake) -> Result<Self, TaskError> {
        Self::with_reader(wake, |request, cancel| {
            du::folder_size(&request.path, &|| {
                cancel.is_cancelled() || request.cancel.is_cancelled()
            })
        })
    }

    pub(super) fn with_reader(
        wake: &Wake,
        mut read: impl FnMut(&Request, &CancelToken) -> Option<u64> + Send + 'static,
    ) -> Result<Self, TaskError> {
        let (requests, input) = mpsc::channel::<Vec<Arc<Request>>>();
        let (output, results) = mpsc::channel();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let worker_wake = wake.clone();
        let task = tasks::spawn("folder-sizes", wake, cancel, move || {
            let mut queue = Vec::new();
            loop {
                if worker_cancel.is_cancelled() {
                    return;
                }
                if queue.is_empty() {
                    match input.recv_timeout(super::POLL_INTERVAL) {
                        Ok(requests) => queue.extend(requests),
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                queue.extend(input.try_iter().flatten());
                while let Some(request) = queue.pop() {
                    if worker_cancel.is_cancelled() {
                        return;
                    }
                    if !request.cancel.is_cancelled() {
                        let bytes = read(&request, &worker_cancel);
                        if output.send(Size { request, bytes }).is_err() {
                            return;
                        }
                        worker_wake.request();
                    }
                    queue.extend(input.try_iter().flatten());
                }
            }
        })?;
        Ok(Self {
            task,
            requests,
            results,
            stopping: false,
        })
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.stopping
    }

    pub(super) fn submit(&self, requests: Vec<Arc<Request>>) -> Result<(), String> {
        self.requests
            .send(requests)
            .map_err(|error| format!("The folder-size worker stopped accepting requests: {error}"))
    }

    pub(super) fn poll(&mut self) -> (Vec<Size>, Option<Result<(), String>>) {
        let terminal = self.task.try_take().map(|result| {
            result.map_err(|error| error.to_string()).and_then(|()| {
                if self.stopping {
                    Ok(())
                } else {
                    Err("The folder-size worker stopped without cancellation.".to_owned())
                }
            })
        });
        (self.results.try_iter().collect(), terminal)
    }

    pub(super) fn stop(&mut self) {
        self.stopping = true;
        self.task.cancel();
    }
}
