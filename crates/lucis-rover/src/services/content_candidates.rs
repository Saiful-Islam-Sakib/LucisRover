//! Bounded accelerator candidates, never a promise of complete literal-text coverage.

use super::{content_svc, documents::ReadErrors};
use crate::everything::{self, QueryStatus, ReadStatus, Results};
use lucis_rover_core::entry::Entry;
use std::{
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) const MAX_CANDIDATES: usize = 1_000;

pub(crate) struct Request<'a> {
    pub root: &'a Path,
    pub terms: &'a [String],
    pub cancel: &'a AtomicBool,
}

/// Admission estimates use candidate metadata; each accepted document still has its own read bound.
pub(crate) struct Warmup {
    bytes: u64,
}

impl Default for Warmup {
    fn default() -> Self {
        Self {
            bytes: 16 * 1024 * 1024,
        }
    }
}

impl Warmup {
    pub fn admit(&mut self, entry: &Entry) -> bool {
        let Some(size) = entry.size.filter(|size| *size <= self.bytes) else {
            return false;
        };
        self.bytes -= size;
        true
    }
}

impl Request<'_> {
    pub fn run(
        &self,
        index: Option<&content_svc::Shared>,
        everything: bool,
        report: impl FnMut(Vec<Entry>, &mut ReadErrors) -> bool,
    ) -> ReadErrors {
        self.run_using(
            || {
                let Some(index) = index.filter(|_| !self.terms.is_empty()) else {
                    return Ok(None);
                };
                if !index.covers(self.root)? {
                    return Ok(None);
                }
                let Some(searcher) = index.searcher()? else {
                    return Ok(None);
                };
                let terms = content_svc::index_terms(self.terms);
                let scope = crate::index_svc::index_path(self.root);
                searcher
                    .search(&terms, Some(&scope), MAX_CANDIDATES, self.cancel)
                    .map(|paths| Some(paths.into_iter().map(Into::into).collect()))
            },
            everything,
            everything::read_status,
            everything::query,
            report,
        )
    }

    fn run_using(
        &self,
        read_index: impl FnOnce() -> Result<Option<Vec<std::path::PathBuf>>, String>,
        everything: bool,
        read_status: impl FnOnce(&AtomicBool) -> Result<ReadStatus, String>,
        query: impl FnOnce(&str, u32, u32, &AtomicBool) -> Result<QueryStatus, String>,
        mut report: impl FnMut(Vec<Entry>, &mut ReadErrors) -> bool,
    ) -> ReadErrors {
        let mut errors = ReadErrors::default();
        if self.cancel.load(Ordering::Acquire) {
            return errors;
        }
        match read_index() {
            Ok(Some(paths)) => {
                let entries = paths
                    .into_iter()
                    .filter_map(|path| self.current(&path, &mut errors))
                    .collect();
                if !report(entries, &mut errors) {
                    return errors;
                }
            }
            Ok(None) => {}
            Err(error) => errors.record(self.root, format!("Content index: {error}")),
        }
        if !everything || self.cancel.load(Ordering::Acquire) {
            return errors;
        }
        if !self.root.is_absolute() || self.root.to_str().is_none() {
            errors.record(
                self.root,
                "Everything cannot represent this scope; verifying files directly",
            );
            return errors;
        }
        match read_status(self.cancel) {
            Ok(ReadStatus::Ready(Some(info))) if info.db_loaded => {}
            Ok(ReadStatus::Ready(Some(_))) => {
                errors.record(self.root, "Everything's database is still loading");
                return errors;
            }
            Ok(ReadStatus::Ready(None) | ReadStatus::Cancelled) => return errors,
            Err(error) => {
                errors.record(self.root, format!("Everything status: {error}"));
                return errors;
            }
        }
        if self.cancel.load(Ordering::Acquire) {
            return errors;
        }
        let mut text = everything::scope(self.root);
        for term in self.terms {
            if term.contains(char::is_whitespace) {
                text.push_str(&format!(" content:\"{term}\""));
            } else {
                text.push_str(&format!(" content:{term}"));
            }
        }
        match query(&text, 0, MAX_CANDIDATES as u32, self.cancel) {
            Ok(QueryStatus::Ready(Results { hits, total })) => {
                if hits.len() > total || hits.len() > MAX_CANDIDATES {
                    errors.record(self.root, "Everything returned inconsistent result counts");
                    return errors;
                }
                report(
                    hits.into_iter().map(|hit| hit.entry()).collect(),
                    &mut errors,
                );
            }
            Ok(QueryStatus::Cancelled) => {}
            Err(error) => errors.record(self.root, format!("Everything query: {error}")),
        }
        errors
    }

    /// Conservative native-prefix checks may skip an alias, but the final walk still verifies it.
    pub fn current(&self, path: &Path, errors: &mut ReadErrors) -> Option<Entry> {
        if self.cancel.load(Ordering::Acquire) || path == self.root {
            return None;
        }
        if !path.starts_with(self.root)
            || path.components().any(|part| part == Component::ParentDir)
        {
            errors.record(
                path,
                "Indexed candidate has no exact scope prefix; verifying the requested folder directly",
            );
            return None;
        }
        let mut parent = path.parent();
        while let Some(directory) = parent.filter(|directory| *directory != self.root) {
            if self.cancel.load(Ordering::Acquire) {
                return None;
            }
            match Entry::from_path(directory) {
                Ok(entry) if entry.is_dir && !entry.is_link => {}
                Ok(_) => {
                    errors.record(
                        path,
                        "Indexed candidate crosses a folder link; verifying the requested folder directly",
                    );
                    return None;
                }
                Err(error) => {
                    errors.record(
                        directory,
                        format!("Couldn't inspect candidate scope: {error}"),
                    );
                    return None;
                }
            }
            parent = directory.parent();
        }
        match Entry::from_path(path) {
            Ok(entry) => Some(entry),
            Err(error) => {
                errors.record(path, format!("Couldn't inspect indexed candidate: {error}"));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
