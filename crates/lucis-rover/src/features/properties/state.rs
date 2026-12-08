//! Feature state and non-rendering logic.

use crate::{
    props,
    services::tasks::{CancelToken, LatestQuery, Wake},
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TrySendError},
};

#[derive(Default)]
pub(crate) struct Properties {
    pub(super) window: Option<PropsWindow>,
    query: LatestQuery<props::State>,
    progress: Option<Receiver<props::State>>,
}

pub(crate) struct PropsWindow {
    pub paths: Vec<PathBuf>,
    pub(super) facts: props::State,
    pub(super) reading: bool,
    pub(super) message: Option<String>,
    pub(super) linux: Option<LinuxEdit>,
}

impl Properties {
    pub(crate) fn is_open(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn open(&mut self, paths: Vec<PathBuf>, wake: &Wake) -> Result<(), String> {
        self.open_with(paths, wake, |paths, cancel, publish| {
            props::gather(paths, cancel.flag(), publish)
        })
    }

    fn open_with(
        &mut self,
        paths: Vec<PathBuf>,
        wake: &Wake,
        work: impl FnOnce(&[PathBuf], &CancelToken, &mut dyn FnMut(&props::State)) -> props::State
        + Send
        + 'static,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Err("Select something first.".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let progress_wake = wake.clone();
        self.progress = Some(rx);
        self.window = Some(PropsWindow {
            paths: paths.clone(),
            facts: props::State::default(),
            reading: true,
            message: None,
            linux: None,
        });
        if let Err(error) = self.query.request("properties-read", wake, move |cancel| {
            work(
                &paths,
                cancel,
                &mut |snapshot| match tx.try_send(snapshot.clone()) {
                    Ok(()) => progress_wake.request(),
                    Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => cancel.cancel(),
                },
            )
        }) {
            let message = format!("Couldn't read properties: {error}");
            self.failed(&message);
            return Err(message);
        }
        Ok(())
    }

    pub(super) fn close(&mut self) {
        self.query.cancel();
        self.progress = None;
        self.window = None;
    }

    pub(crate) fn poll(&mut self) -> Vec<String> {
        if let Some(rx) = &self.progress
            && let Ok(snapshot) = rx.try_recv()
            && let Some(window) = &mut self.window
        {
            window.facts = snapshot;
        }
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired Properties read failed: {error}"));
        }
        if let Some(result) = update.value {
            self.progress = None;
            match result {
                Ok(snapshot) => {
                    if let Some(window) = &mut self.window {
                        window.facts = snapshot;
                        window.reading = false;
                    }
                }
                Err(error) => {
                    let message = format!("Couldn't read properties: {error}");
                    self.failed(&message);
                    notices.push(message);
                }
            }
        }
        notices
    }

    fn failed(&mut self, message: &str) {
        self.progress = None;
        if let Some(window) = &mut self.window {
            window.reading = false;
            window.message = Some(format!(
                "{message}\nThe displayed details may be incomplete."
            ));
        }
    }
}

/// The chmod/chown editor's state for a file inside WSL.
pub(super) struct LinuxEdit {
    pub(super) base: crate::wsl::LinuxMeta,
    pub(super) mode: u32,
    pub(super) user: String,
    pub(super) group: String,
    pub(super) recursive: bool,
    pub(super) as_root: bool,
    pub(super) busy: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

#[cfg(test)]
mod tests;
