//! Feature state and non-rendering logic.

use super::edits::Editing;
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
    pub(super) query: LatestQuery<props::State>,
    pub(super) progress: Option<Receiver<props::State>>,
    pub(super) editing: Option<Editing>,
    pub(super) closing: bool,
}

pub(crate) struct PropsWindow {
    pub paths: Vec<PathBuf>,
    pub(super) facts: props::State,
    pub(super) reading: bool,
    pub(super) message: Option<String>,
    pub(super) linux: Option<LinuxEdit>,
    pub(super) edit_blocked: bool,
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
            edit_blocked: false,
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
            window.update_facts(snapshot);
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
                        window.update_facts(snapshot);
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
            let detail = format!("{message}\nThe displayed details may be incomplete.");
            window.message = Some(match window.message.take() {
                Some(earlier) => format!("{earlier}\n{detail}"),
                None => detail,
            });
        }
    }
}

impl PropsWindow {
    fn update_facts(&mut self, snapshot: props::State) {
        if self.linux.is_none() {
            self.linux = snapshot
                .item
                .as_ref()
                .and_then(|item| item.linux.as_ref())
                .and_then(|result| result.as_ref().ok())
                .map(LinuxEdit::new);
        }
        self.facts = snapshot;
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
}

impl LinuxEdit {
    fn new(base: &crate::wsl::LinuxMeta) -> Self {
        Self {
            base: base.clone(),
            mode: base.mode,
            user: base.user.clone(),
            group: base.group.clone(),
            recursive: false,
            as_root: false,
        }
    }
}

#[cfg(test)]
mod tests;
