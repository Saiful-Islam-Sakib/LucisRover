use super::tasks::{CancelToken, LatestQuery, TaskError, Wake};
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
    errors: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Places {
    snapshot: Option<Snapshot>,
    query: LatestQuery<Option<Snapshot>>,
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
        self.refresh_using(wake, discover)
    }

    fn refresh_using(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Option<Snapshot> + Send + 'static,
    ) -> Result<(), String> {
        self.error = None;
        self.query
            .request("places", wake, work)
            .map_err(|error| self.failed(error))
    }

    pub(crate) fn poll(&mut self) -> Vec<String> {
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired locations request failed: {error}"));
        }
        if let Some(result) = update.value {
            match result {
                Ok(Some(snapshot)) => {
                    self.error = (!snapshot.errors.is_empty()).then(|| {
                        format!(
                            "Some locations couldn't be inspected:\n{}",
                            snapshot.errors.join("\n")
                        )
                    });
                    if let Some(error) = &self.error {
                        notices.push(error.clone());
                    }
                    self.snapshot = Some(snapshot);
                }
                result => {
                    let error = result.err().unwrap_or_else(|| TaskError::Incomplete {
                        name: "places".into(),
                    });
                    notices.push(self.failed(error));
                }
            }
        }
        notices
    }

    fn failed(&mut self, error: TaskError) -> String {
        let message = format!("Couldn't load locations: {error}");
        self.error = Some(message.clone());
        message
    }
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
    let drives = win::drives(cancel);
    if drives.cancelled || cancel.is_cancelled() {
        return None;
    }
    let wsl = win::wsl_distros(cancel);
    if wsl.cancelled || cancel.is_cancelled() {
        return None;
    }
    let mut errors = drives.errors;
    errors.extend(wsl.errors);
    Some(Snapshot {
        quick,
        drives: drives.items,
        wsl: wsl.items,
        errors,
    })
}

#[cfg(test)]
mod tests;
