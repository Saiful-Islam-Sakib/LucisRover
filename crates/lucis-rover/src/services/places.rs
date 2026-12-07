use super::tasks::{self, CancelToken, Task, TaskError, Wake};
use crate::win::{self, DriveInfo};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KnownFolder {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

pub(crate) struct Snapshot {
    pub(crate) quick: Vec<(KnownFolder, PathBuf)>,
    pub(crate) drives: Vec<DriveInfo>,
    pub(crate) wsl: Vec<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Places {
    snapshot: Option<Snapshot>,
    task: Option<Task<Option<Snapshot>>>,
    pending: bool,
    error: Option<String>,
}

impl Places {
    pub(crate) fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn clear(&mut self) {
        self.snapshot = None;
    }

    pub(crate) fn refresh(&mut self, wake: &Wake) -> Result<(), String> {
        self.refresh_using(|| start(wake))
    }

    fn refresh_using(
        &mut self,
        start: impl FnOnce() -> Result<Task<Option<Snapshot>>, TaskError>,
    ) -> Result<(), String> {
        self.pending = true;
        if let Some(task) = &self.task {
            task.cancel();
            return Ok(());
        }
        self.start_using(start)
    }

    fn start_using(
        &mut self,
        start: impl FnOnce() -> Result<Task<Option<Snapshot>>, TaskError>,
    ) -> Result<(), String> {
        self.pending = false;
        self.error = None;
        match start() {
            Ok(task) => {
                self.task = Some(task);
                Ok(())
            }
            Err(error) => Err(self.failed(error)),
        }
    }

    pub(crate) fn poll(&mut self, wake: &Wake) -> Vec<String> {
        self.poll_using(|| start(wake))
    }

    fn poll_using(
        &mut self,
        start: impl FnOnce() -> Result<Task<Option<Snapshot>>, TaskError>,
    ) -> Vec<String> {
        let mut notices = Vec::new();
        if let Some(result) = self.task.as_mut().and_then(Task::try_take) {
            self.task = None;
            if self.pending {
                if let Err(error) = result {
                    notices.push(format!("A retired locations request failed: {error}"));
                }
            } else {
                match result {
                    Ok(Some(snapshot)) => {
                        self.snapshot = Some(snapshot);
                        self.error = None;
                    }
                    result => {
                        let error = result.err().unwrap_or_else(|| TaskError::Incomplete {
                            name: "places".into(),
                        });
                        notices.push(self.failed(error));
                    }
                }
            }
        }
        if self.task.is_none()
            && self.pending
            && let Err(error) = self.start_using(start)
        {
            notices.push(error);
        }
        notices
    }

    fn failed(&mut self, error: TaskError) -> String {
        let message = format!("Couldn't load locations: {error}");
        self.error = Some(message.clone());
        message
    }
}

fn start(wake: &Wake) -> Result<Task<Option<Snapshot>>, TaskError> {
    let cancel = CancelToken::default();
    let control = cancel.clone();
    tasks::spawn("places", wake, cancel, move || discover(&control))
}

fn discover(cancel: &CancelToken) -> Option<Snapshot> {
    let mut quick = Vec::new();
    for kind in [
        KnownFolder::Home,
        KnownFolder::Desktop,
        KnownFolder::Documents,
        KnownFolder::Downloads,
        KnownFolder::Pictures,
        KnownFolder::Music,
        KnownFolder::Videos,
    ] {
        if cancel.is_cancelled() {
            return None;
        }
        let path = match kind {
            KnownFolder::Home => dirs::home_dir(),
            KnownFolder::Desktop => dirs::desktop_dir(),
            KnownFolder::Documents => dirs::document_dir(),
            KnownFolder::Downloads => dirs::download_dir(),
            KnownFolder::Pictures => dirs::picture_dir(),
            KnownFolder::Music => dirs::audio_dir(),
            KnownFolder::Videos => dirs::video_dir(),
        };
        if let Some(path) = path {
            quick.push((kind, path));
        }
    }
    if cancel.is_cancelled() {
        return None;
    }
    let drives = win::drives();
    if cancel.is_cancelled() {
        return None;
    }
    let wsl = win::wsl_distros();
    (!cancel.is_cancelled()).then_some(Snapshot { quick, drives, wsl })
}

#[cfg(test)]
mod tests;
