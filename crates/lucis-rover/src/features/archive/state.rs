//! Feature state and non-rendering logic.

use crate::{
    archive::{ArchiveListing, Catalog},
    services::{
        tasks::{self, CancelToken, Task},
        wake::Wake,
    },
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};

struct Opening {
    name: String,
    task: Task<()>,
    completed: Receiver<Result<(), String>>,
}

pub(crate) struct ArchiveState {
    pub open: bool,
    pub path: Option<PathBuf>,
    pub(super) prefix: String,
    pub(super) catalog: Option<Arc<Catalog>>,
    pub(super) listing: Option<ArchiveListing>,
    pub(super) error: Option<String>,
    catalog_task: Option<Task<Result<Arc<Catalog>, String>>>,
    openings: Vec<Opening>,
    closing: bool,
    notice_tx: Sender<String>,
    notices: Receiver<String>,
}

impl Default for ArchiveState {
    fn default() -> Self {
        let (notice_tx, notices) = mpsc::channel();
        Self {
            open: false,
            path: None,
            prefix: String::new(),
            catalog: None,
            listing: None,
            error: None,
            catalog_task: None,
            openings: Vec::new(),
            closing: false,
            notice_tx,
            notices,
        }
    }
}

impl ArchiveState {
    pub(super) fn request(&mut self, path: PathBuf, wake: &Wake) -> Result<(), String> {
        self.start_catalog(path.clone(), wake, move |cancel| {
            if cancel.is_cancelled() {
                return Err("Reading the archive was cancelled.".into());
            }
            let result = crate::archive::catalog(&path, crate::archive::BROWSE_LIMIT, &|| {
                !cancel.is_cancelled()
            });
            if cancel.is_cancelled() {
                return Err("Reading the archive was cancelled.".into());
            }
            result.map(Arc::new)
        })
    }

    fn start_catalog(
        &mut self,
        path: PathBuf,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Arc<Catalog>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.require_running()?;
        self.catalog_task = None;
        self.open = true;
        self.path = Some(path);
        self.prefix.clear();
        self.catalog = None;
        self.listing = None;
        self.error = None;
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        match tasks::spawn("archive-catalog", wake, cancel, move || {
            work(&worker_cancel)
        }) {
            Ok(task) => {
                self.catalog_task = Some(self.report_retired(task));
                Ok(())
            }
            Err(error) => {
                let error = error.to_string();
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn report_retired<T: Send + 'static>(&self, task: Task<T>) -> Task<T> {
        let tx = self.notice_tx.clone();
        task.on_failure(move |error| {
            if tx.send(error.to_string()).is_err() {
                eprintln!("{error}");
            }
        })
    }

    pub(super) fn loading(&self) -> bool {
        self.catalog_task.is_some()
    }

    pub(crate) fn opening(&self) -> bool {
        !self.openings.is_empty()
    }

    fn require_running(&self) -> Result<(), String> {
        if self.closing {
            Err("Closing is waiting for archive tasks. Choose Keep running before opening another archive file.".into())
        } else {
            Ok(())
        }
    }

    pub(super) fn open_file(&mut self, name: String, wake: &Wake) -> Result<(), String> {
        let archive = self
            .path
            .clone()
            .ok_or("Open an archive before selecting one of its files.")?;
        self.start_open(name.clone(), wake, move |cancel| {
            let file =
                crate::archive::extract_one(&archive, &name, &std::env::temp_dir(), &|| {
                    !cancel.is_cancelled()
                })?;
            file.open_with(|path| {
                if cancel.is_cancelled() {
                    Err("Opening the archive copy was cancelled.".into())
                } else {
                    crate::win::shell_open(path)
                }
            })
        })
    }

    fn start_open(
        &mut self,
        name: String,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.require_running()?;
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let (tx, completed) = mpsc::channel();
        let task = tasks::spawn("archive-open", wake, cancel, move || {
            if let Err(lost) = tx.send(work(&worker_cancel))
                && let Err(error) = lost.0
            {
                eprintln!("{error}");
            }
        })
        .map_err(|error| error.to_string())?;
        let task = self.report_retired(task);
        self.openings.push(Opening {
            name,
            task,
            completed,
        });
        Ok(())
    }

    pub(crate) fn block_openings(&mut self) {
        self.closing = true;
    }

    pub(crate) fn cancel_openings(&mut self) {
        self.block_openings();
        for opening in &self.openings {
            opening.task.cancel();
        }
    }

    pub(crate) fn keep_running(&mut self) {
        self.closing = false;
    }

    pub(super) fn poll(&mut self) -> Vec<String> {
        let mut notices: Vec<_> = self.notices.try_iter().collect();
        if let Some(task) = &mut self.catalog_task
            && let Some(result) = task.try_take()
        {
            self.catalog_task = None;
            self.loaded(result.unwrap_or_else(|error| Err(error.to_string())));
        }
        for index in (0..self.openings.len()).rev() {
            let Some(exit) = self.openings[index].task.try_take() else {
                continue;
            };
            let opening = self.openings.remove(index);
            match opening.completed.try_recv() {
                Ok(Ok(())) => {
                    if let Err(error) = exit {
                        notices.push(format!(
                            "The archive copy of {} was opened, but {error}",
                            opening.name
                        ));
                    }
                }
                Ok(Err(error)) => notices.push(match exit {
                    Ok(()) => error,
                    Err(task_error) => format!("{error}\n{task_error}"),
                }),
                Err(_) => notices.push(format!(
                    "The archive-file Open worker for {} stopped without a completion report; its launch outcome wasn't confirmed. {}",
                    opening.name,
                    exit.err().map_or_else(String::new, |error| error.to_string())
                )),
            }
        }
        notices
    }

    fn loaded(&mut self, result: Result<Arc<Catalog>, String>) {
        match result {
            Ok(catalog) => {
                self.catalog = Some(catalog);
                self.error = None;
                self.refresh_listing();
            }
            Err(error) => {
                self.catalog = None;
                self.listing = None;
                self.error = Some(error);
            }
        }
    }

    pub(super) fn close(&mut self) {
        self.catalog_task = None;
        self.open = false;
        self.path = None;
        self.prefix.clear();
        self.catalog = None;
        self.listing = None;
        self.error = None;
    }

    pub(super) fn enter(&mut self, name: &str) {
        self.prefix.push_str(name);
        self.prefix.push('/');
        self.refresh_listing();
    }

    pub(super) fn up(&mut self) {
        self.prefix = self
            .prefix
            .trim_end_matches('/')
            .rsplit_once('/')
            .map_or_else(String::new, |(parent, _)| format!("{parent}/"));
        self.refresh_listing();
    }

    fn refresh_listing(&mut self) {
        self.listing = self
            .catalog
            .as_ref()
            .map(|catalog| crate::archive::children(catalog, &self.prefix));
    }
}

#[cfg(test)]
mod tests;
