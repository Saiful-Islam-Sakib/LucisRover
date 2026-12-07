//! Owned path suggestions; closing the palette retires reads without losing exit ownership.

use super::tasks::{CancelToken, LatestQuery, Wake};
use lucis_rover_core::path::resolve_input;
use std::path::{Path, PathBuf};

mod scan;

#[derive(Debug, Default)]
pub(crate) struct Completion {
    pub(crate) exact: Option<PathBuf>,
    pub(crate) children: Vec<PathBuf>,
    warning: Option<String>,
}

#[derive(PartialEq, Eq)]
struct Input {
    query: String,
    base: Option<PathBuf>,
    commands: bool,
}

#[derive(Default)]
pub(crate) struct PathCompletions {
    input: Option<Input>,
    query: LatestQuery<Result<Completion, String>>,
    snapshot: Option<Completion>,
    error: Option<String>,
}

impl PathCompletions {
    pub(crate) fn snapshot(&self) -> Option<&Completion> {
        self.snapshot.as_ref()
    }

    pub(crate) fn diagnostic(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| {
            self.snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.warning.as_deref())
        })
    }

    pub(crate) fn request(
        &mut self,
        query: &str,
        base: Option<&Path>,
        commands: bool,
        wake: &Wake,
    ) {
        let query = query.trim();
        let input = Input {
            query: query.to_owned(),
            base: base.map(Path::to_path_buf),
            commands,
        };
        if self.input.as_ref() == Some(&input) {
            return;
        }
        self.clear();
        self.input = Some(input);
        if commands || query.starts_with('>') || !query.contains(['\\', '/', ':', '%', '~']) {
            return;
        }
        let path = match resolve_input(query, base) {
            Ok(path) => path,
            Err(error) => {
                self.error = Some(format!("Couldn't resolve the typed path: {error}"));
                return;
            }
        };
        let trailing_separator = query.ends_with(['\\', '/']);
        self.start(wake, move |cancel| {
            scan::complete(&path, trailing_separator, cancel)
        });
    }

    fn start(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Completion, String> + Send + 'static,
    ) {
        self.snapshot = None;
        self.error = None;
        if let Err(error) = self.query.request("path-completion", wake, work) {
            self.error = Some(format!("Couldn't complete the typed path: {error}"));
        }
    }

    pub(crate) fn clear(&mut self) {
        self.query.cancel();
        self.input = None;
        self.snapshot = None;
        self.error = None;
    }

    pub(crate) fn retry(&mut self) {
        self.input = None;
    }

    pub(crate) fn poll(&mut self) -> Vec<String> {
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired path completion failed: {error}"));
        }
        if let Some(result) = update.value {
            match result {
                Ok(Ok(snapshot)) => {
                    self.snapshot = Some(snapshot);
                    self.error = None;
                }
                Ok(Err(error)) => self.error = Some(error),
                Err(error) => {
                    let message = format!("Couldn't complete the typed path: {error}");
                    self.error = Some(message.clone());
                    notices.push(message);
                }
            }
        }
        notices
    }
}

#[cfg(test)]
mod tests;
