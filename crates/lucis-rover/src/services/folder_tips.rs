//! Bounded hover summaries with one actual-live query and eviction-safe cache ownership.

use super::{
    listing_changes::{ListingRevisions, PaneListing},
    tasks::{CancelToken, LatestQuery, Wake},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

mod scan;

const MAX_CACHED: usize = 256;

#[derive(Default)]
pub(crate) struct FolderTips {
    cache: HashMap<PathBuf, Option<String>>,
    query: LatestQuery<Result<String, String>>,
    current: Option<PathBuf>,
    wanted: bool,
    observed: ListingRevisions,
}

impl FolderTips {
    pub(crate) fn get(&self, path: &Path) -> Option<Option<&str>> {
        self.cache.get(path).map(|tip| tip.as_deref())
    }

    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changes = self.observed.update(panes);
        if self
            .current
            .as_deref()
            .is_some_and(|path| changes.affects(path))
        {
            self.retire_current();
        }
        self.cache.retain(|path, _| !changes.affects(path));
    }

    pub(crate) fn begin_frame(&mut self) -> Vec<String> {
        self.wanted = false;
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired folder-tip request failed: {error}"));
        }
        if let Some(result) = update.value {
            let result = match result {
                Ok(result) => result,
                Err(error) => {
                    let message = format!("Couldn't calculate the folder tip: {error}");
                    notices.push(message.clone());
                    Err(message)
                }
            };
            if let Some(path) = self.current.take()
                && let Some(slot) = self.cache.get_mut(&path)
            {
                *slot = Some(match result {
                    Ok(summary) => summary,
                    Err(error) => format!("{error}\nRefresh to retry."),
                });
            }
        }
        notices
    }

    pub(crate) fn end_frame(&mut self) {
        if !self.wanted {
            self.retire_current();
        }
    }

    pub(crate) fn request(&mut self, path: &Path, wake: &Wake) -> Result<(), String> {
        let input = path.to_path_buf();
        self.request_using(path, wake, move |cancel| scan::summarize(&input, cancel))
    }

    fn request_using(
        &mut self,
        path: &Path,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<String, String> + Send + 'static,
    ) -> Result<(), String> {
        self.wanted = true;
        if self.current.as_deref() == Some(path) {
            return Ok(());
        }
        self.retire_current();
        if self.cache.contains_key(path) {
            return Ok(());
        }
        if self.cache.len() >= MAX_CACHED {
            self.cache.clear();
        }
        self.cache.insert(path.to_path_buf(), None);
        self.current = Some(path.to_path_buf());
        if let Err(error) = self.query.request("folder-tip", wake, work) {
            let message = format!("Couldn't calculate the folder tip: {error}\nRefresh to retry.");
            self.current = None;
            self.cache.insert(path.to_path_buf(), Some(message.clone()));
            return Err(message);
        }
        Ok(())
    }

    fn retire_current(&mut self) {
        self.query.cancel();
        if let Some(path) = self.current.take()
            && self.cache.get(&path).is_some_and(Option::is_none)
        {
            self.cache.remove(&path);
        }
    }
}

#[cfg(test)]
mod tests;
