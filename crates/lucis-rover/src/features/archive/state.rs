//! Feature state and non-rendering logic.

use crate::{
    archive::{ArchiveListing, Catalog},
    services::{
        tasks::{self, CancelToken, Task},
        wake::Wake,
    },
};
use lucis_rover_core::provider::{ArchiveLocation, Location, LocationProvider, ProviderEntry};
use std::{
    io,
    path::{Path, PathBuf},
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
    location: Option<ArchiveLocation>,
    back: Vec<ArchiveLocation>,
    forward: Vec<ArchiveLocation>,
    pub(super) selected: usize,
    pub(super) scroll_to_selected: bool,
    pub(super) catalog: Option<Arc<Catalog>>,
    pub(super) listing: Option<ArchiveListing>,
    pub(super) error: Option<String>,
    catalog_task: Option<Task<Result<Arc<Catalog>, String>>>,
    catalog_cancelled: bool,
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
            location: None,
            back: Vec::new(),
            forward: Vec::new(),
            selected: 0,
            scroll_to_selected: false,
            catalog: None,
            listing: None,
            error: None,
            catalog_task: None,
            catalog_cancelled: false,
            openings: Vec::new(),
            closing: false,
            notice_tx,
            notices,
        }
    }
}

impl ArchiveState {
    pub(crate) fn deferred(location: ArchiveLocation) -> Self {
        Self {
            open: true,
            location: Some(location),
            ..Self::default()
        }
    }

    pub(crate) fn location(&self) -> Option<&ArchiveLocation> {
        self.location.as_ref()
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.location.as_ref().map(ArchiveLocation::container)
    }

    pub(super) fn prefix(&self) -> String {
        self.location
            .as_ref()
            .filter(|location| !location.member().is_empty())
            .map_or_else(String::new, |location| format!("{}/", location.member()))
    }

    pub(crate) fn entry_count(&self) -> Option<usize> {
        self.listing.as_ref().map(|listing| listing.entries.len())
    }

    pub(super) fn select(&mut self, index: usize) {
        if let Some(listing) = &self.listing {
            self.selected = index.min(listing.entries.len().saturating_sub(1));
        }
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        self.select(self.selected.saturating_add_signed(delta));
        self.scroll_to_selected = true;
    }

    pub(super) fn selected_entry(&self) -> Option<&crate::archive::ArchiveEntry> {
        self.listing.as_ref()?.entries.get(self.selected)
    }

    pub(crate) fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub(crate) fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub(super) fn back(&mut self) {
        if let Some(previous) = self.back.pop() {
            if let Some(current) = self.location.replace(previous) {
                self.forward.push(current);
            }
            self.selected = 0;
            self.scroll_to_selected = true;
            self.refresh_listing();
        }
    }

    pub(super) fn forward(&mut self) {
        if let Some(next) = self.forward.pop() {
            if let Some(current) = self.location.replace(next) {
                self.back.push(current);
            }
            self.selected = 0;
            self.scroll_to_selected = true;
            self.refresh_listing();
        }
    }

    pub(super) fn refresh(&mut self, wake: &Wake) -> Result<(), String> {
        let location = self.location.clone().ok_or("No archive is open.")?;
        let back = std::mem::take(&mut self.back);
        let forward = std::mem::take(&mut self.forward);
        let selected = self.selected;
        let result = self.request(location.container().to_path_buf(), wake);
        self.location = Some(location);
        self.back = back;
        self.forward = forward;
        self.selected = selected;
        result
    }

    pub(crate) fn start_deferred(&mut self, wake: &Wake) {
        if !self.closing
            && self.catalog_task.is_none()
            && self.catalog.is_none()
            && self.error.is_none()
            && let Some(location) = self.location.clone()
        {
            let result = self.request(location.container().to_path_buf(), wake);
            self.location = Some(location);
            if let Err(error) = result {
                self.error = Some(error);
            }
        }
    }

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
        self.catalog_cancelled = false;
        self.open = true;
        self.location = Some(ArchiveLocation::root(path));
        self.back.clear();
        self.forward.clear();
        self.selected = 0;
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

    pub(crate) fn loading(&self) -> bool {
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
            .path()
            .map(Path::to_path_buf)
            .ok_or("Open an archive before selecting one of its files.")?;
        self.open_file_at(archive, name, wake)
    }

    pub(super) fn open_file_at(
        &mut self,
        archive: PathBuf,
        name: String,
        wake: &Wake,
    ) -> Result<(), String> {
        self.open_file_at_using(
            archive,
            name,
            std::env::temp_dir(),
            wake,
            crate::win::shell_open,
        )
    }

    fn open_file_at_using(
        &mut self,
        archive: PathBuf,
        name: String,
        temporary: PathBuf,
        wake: &Wake,
        launch: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.start_open(name.clone(), wake, move |cancel| {
            let file = crate::archive::extract_one(&archive, &name, &temporary, &|| {
                !cancel.is_cancelled()
            })?;
            file.open_with(|path| {
                if cancel.is_cancelled() {
                    Err("Opening the archive copy was cancelled.".into())
                } else {
                    launch(path)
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

    pub(crate) fn shutdown_catalog(&mut self) {
        self.closing = true;
        if let Some(task) = &self.catalog_task {
            self.catalog_cancelled = true;
            task.cancel();
        }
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

    pub(crate) fn poll(&mut self) -> Vec<String> {
        let mut notices: Vec<_> = self.notices.try_iter().collect();
        if let Some(task) = &mut self.catalog_task
            && let Some(result) = task.try_take()
        {
            self.catalog_task = None;
            if std::mem::take(&mut self.catalog_cancelled) {
                if let Err(error) = result.unwrap_or_else(|error| Err(error.to_string())) {
                    notices.push(error);
                }
            } else {
                self.loaded(result.unwrap_or_else(|error| Err(error.to_string())));
            }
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
        self.location = None;
        self.back.clear();
        self.forward.clear();
        self.catalog = None;
        self.listing = None;
        self.error = None;
    }

    pub(super) fn enter(&mut self, name: &str) {
        let Some(location) = &self.location else {
            self.error = Some("Open an archive before browsing its folders.".into());
            return;
        };
        if !self.listing.as_ref().is_some_and(|listing| {
            listing
                .entries
                .iter()
                .any(|entry| entry.name == name && entry.is_dir)
        }) {
            self.error = Some(
                "The selected archive folder is no longer in this listing. Refresh the archive."
                    .into(),
            );
            return;
        }
        match location.child(name) {
            Ok(location) => self.go(location),
            Err(error) => {
                self.error = Some(error.to_string());
            }
        }
    }

    pub(super) fn up(&mut self) {
        if let Some(parent) = self.location.as_ref().and_then(ArchiveLocation::parent) {
            self.go(parent);
        }
    }

    fn go(&mut self, location: ArchiveLocation) {
        if let Some(previous) = self.location.replace(location) {
            self.back.push(previous);
            if self.back.len() > 100 {
                self.back.remove(0);
            }
        }
        self.forward.clear();
        self.selected = 0;
        self.scroll_to_selected = true;
        self.refresh_listing();
    }

    fn refresh_listing(&mut self) {
        let (Some(catalog), Some(location)) = (&self.catalog, &self.location) else {
            self.listing = None;
            return;
        };
        let provider = crate::archive::provider::ArchiveProvider {
            container: location.container().to_path_buf(),
            catalog: catalog.clone(),
        };
        let mut entries = Vec::new();
        match provider.list(
            &Location::Archive(location.clone()),
            &CancelToken::default(),
            &mut |entry| {
                let ProviderEntry::Virtual(entry) = entry else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Archive listing returned a native mutation target.",
                    ));
                };
                entries.push(crate::archive::ArchiveEntry {
                    name: entry.name,
                    is_dir: entry.is_dir,
                    size: entry.size,
                });
                Ok(())
            },
        ) {
            Ok(summary) => {
                self.error = None;
                self.scroll_to_selected = true;
                self.listing = Some(ArchiveListing {
                    entries,
                    truncated: summary.truncated,
                });
                self.select(self.selected);
            }
            Err(error) => {
                self.listing = None;
                self.error = Some(error.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests;
