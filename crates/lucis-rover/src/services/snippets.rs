//! Immutable content-query contexts with bounded queues and actual-exit read ownership.

use super::{
    listing_changes::{ListingRevisions, PaneListing},
    operation_changes::Changes,
    tasks::{CancelToken, LatestQuery, Wake},
};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    time::Instant,
};

mod scan;

const MAX_CACHED: usize = 1_500;
const MAX_QUEUED: usize = 400;
pub(crate) const SNIPPET_WIDTH: usize = 140;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    path: PathBuf,
    terms: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Snippet {
    Line(String),
    NoMatch,
    Error(String),
}

struct Cached {
    value: Option<Snippet>,
    wanted: bool,
    used: Instant,
}

#[derive(Default)]
pub(crate) struct Snippets {
    cache: HashMap<Key, Cached>,
    queued: VecDeque<Key>,
    current: Option<Key>,
    query: LatestQuery<Result<Option<String>, String>>,
    observed: ListingRevisions,
}

impl Snippets {
    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changes = self.observed.update(panes);
        self.invalidate_related(&changes);
    }

    pub(crate) fn invalidate_related(&mut self, changes: &Changes) {
        if let Some(key) = self
            .current
            .as_ref()
            .filter(|key| changes.affects(&key.path))
            .cloned()
        {
            self.forget(&key);
        }
        self.cache.retain(|key, _| !changes.affects(&key.path));
        self.queued.retain(|key| !changes.affects(&key.path));
    }

    pub(crate) fn begin_frame(&mut self) -> Vec<String> {
        for cached in self.cache.values_mut() {
            cached.wanted = false;
        }
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired content-snippet request failed: {error}"));
        }
        if let Some(result) = update.value
            && let Some(key) = self.current.take()
        {
            let result = result
                .map_err(|error| error.to_string())
                .and_then(std::convert::identity);
            match result {
                Ok(line) => {
                    if let Some(cached) = self.cache.get_mut(&key) {
                        cached.value = Some(match line {
                            Some(line) => Snippet::Line(line),
                            None => Snippet::NoMatch,
                        });
                    }
                }
                Err(error) => notices.push(self.fail(&key, &error)),
            }
        }
        notices
    }

    /// Marks this immutable path/query context as visible; `None` means it is pending.
    pub(crate) fn request(&mut self, path: &Path, terms: &[String]) -> Option<&Snippet> {
        if terms.is_empty() {
            return None;
        }
        let key = Key {
            path: path.to_path_buf(),
            terms: terms.to_vec(),
        };
        if !self.cache.contains_key(&key)
            && self.cache.len() >= MAX_CACHED
            && let Some(old) = self
                .cache
                .iter()
                .min_by_key(|(_, cached)| (cached.wanted, cached.used))
                .map(|(key, _)| key.clone())
        {
            self.forget(&old);
        }
        let cached = self.cache.entry(key.clone()).or_insert_with(|| Cached {
            value: None,
            wanted: true,
            used: Instant::now(),
        });
        cached.wanted = true;
        cached.used = Instant::now();
        if cached.value.is_none() && self.current.as_ref() != Some(&key) {
            self.queued.retain(|pending| pending != &key);
            if self.queued.len() >= MAX_QUEUED
                && let Some(old) = self.queued.pop_front()
            {
                self.cache.remove(&old);
            }
            self.queued.push_back(key.clone());
        }
        self.cache
            .get(&key)
            .and_then(|cached| cached.value.as_ref())
    }

    pub(crate) fn end_frame(&mut self, wake: &Wake) -> Vec<String> {
        self.end_frame_using(wake, scan::read)
    }

    fn end_frame_using(
        &mut self,
        wake: &Wake,
        read: impl FnOnce(&Path, &[String], &CancelToken) -> Result<Option<String>, String>
        + Send
        + 'static,
    ) -> Vec<String> {
        if let Some(key) = self
            .current
            .as_ref()
            .filter(|key| !self.cache.get(*key).is_some_and(|cached| cached.wanted))
            .cloned()
        {
            self.forget(&key);
        }
        self.queued.retain(|key| {
            self.cache
                .get(key)
                .is_some_and(|cached| cached.wanted && cached.value.is_none())
        });
        self.cache
            .retain(|_, cached| cached.wanted || cached.value.is_some());
        if self.query.is_busy() {
            return Vec::new();
        }
        let Some(key) = self.queued.pop_back() else {
            return Vec::new();
        };
        self.current = Some(key.clone());
        let input = key.clone();
        if let Err(error) = self.query.request("content-snippet", wake, move |cancel| {
            read(&input.path, &input.terms, cancel)
        }) {
            self.current = None;
            return vec![self.fail(&key, &error.to_string())];
        }
        Vec::new()
    }

    fn fail(&mut self, key: &Key, error: &str) -> String {
        let message = format!(
            "Couldn't read the content snippet for {}: {error}\nRefresh to retry.",
            key.path.display()
        );
        if let Some(cached) = self.cache.get_mut(key) {
            cached.value = Some(Snippet::Error(message.clone()));
        }
        message
    }

    fn forget(&mut self, key: &Key) {
        if self.current.as_ref() == Some(key) {
            self.query.cancel();
            self.current = None;
        }
        self.cache.remove(key);
        self.queued.retain(|pending| pending != key);
    }
}

#[cfg(test)]
mod tests;
