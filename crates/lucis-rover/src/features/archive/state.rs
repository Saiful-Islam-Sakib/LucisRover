//! Feature state and non-rendering logic.

use crate::archive::{ArchiveListing, Catalog};
use std::{path::PathBuf, sync::Arc};

#[derive(Default)]
pub(crate) struct ArchiveState {
    pub open: bool,
    pub(super) request_id: u64,
    pub path: Option<PathBuf>,
    pub(super) prefix: String,
    pub(super) loading: bool,
    pub(super) catalog: Option<Arc<Catalog>>,
    pub(super) listing: Option<ArchiveListing>,
    pub(super) error: Option<String>,
}

impl ArchiveState {
    pub(super) fn begin(&mut self, path: PathBuf) -> u64 {
        self.open = true;
        self.path = Some(path);
        self.prefix.clear();
        self.request_id = self.request_id.wrapping_add(1);
        self.loading = true;
        self.catalog = None;
        self.listing = None;
        self.error = None;
        self.request_id
    }

    pub(super) fn loaded(&mut self, request_id: u64, result: Result<Arc<Catalog>, String>) {
        if request_id != self.request_id {
            return;
        }
        self.loading = false;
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
mod tests {
    use super::*;
    use crate::archive::RawEntry;

    #[test]
    fn reopening_rejects_stale_results_and_resets_catalog_navigation() {
        let mut state = ArchiveState::default();
        let old = state.begin(PathBuf::from("old.zip"));
        let current = state.begin(PathBuf::from("current.zip"));
        state.loaded(old, Err("old request failed".into()));
        assert!(state.loading);
        assert!(state.error.is_none());
        state.loaded(
            current,
            Ok(Arc::new(Catalog {
                entries: vec![RawEntry {
                    name: "folder/file.txt".into(),
                    is_dir: false,
                    size: Some(5),
                    modified: None,
                }],
                ..Catalog::default()
            })),
        );
        state.enter("folder");
        assert_eq!(state.prefix, "folder/");
        assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "file.txt");
        state.up();
        assert_eq!(state.listing.as_ref().unwrap().entries[0].name, "folder");
        state.enter("folder");
        state.begin(PathBuf::from("next.zip"));
        assert!(state.prefix.is_empty());
        assert!(state.catalog.is_none());
        assert!(state.listing.is_none());
    }
}
