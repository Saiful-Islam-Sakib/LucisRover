//! Read-only projection of an owned archive catalog into the shared location interface.

use std::{io, path::PathBuf, sync::Arc};

use lucis_rover_core::{
    provider::{ListSummary, Location, LocationProvider, ProviderEntry, VirtualEntry},
    tasks::CancelToken,
};

use super::Catalog;

pub(crate) struct ArchiveProvider {
    pub(crate) container: PathBuf,
    pub(crate) catalog: Arc<Catalog>,
}

impl LocationProvider for ArchiveProvider {
    fn list(
        &self,
        location: &Location,
        cancel: &CancelToken,
        emit: &mut dyn FnMut(ProviderEntry) -> io::Result<()>,
    ) -> io::Result<ListSummary> {
        let Location::Archive(location) = location else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Expected an archive location.",
            ));
        };
        if location.container() != self.container {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The archive catalog belongs to a different container.",
            ));
        }
        let check = || {
            if cancel.is_cancelled() {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Archive listing cancelled.",
                ))
            } else {
                Ok(())
            }
        };
        check()?;
        if !location.member().is_empty()
            && !self.catalog.entries.iter().any(|entry| {
                (entry.is_dir && entry.name == location.member())
                    || entry
                        .name
                        .strip_prefix(location.member())
                        .is_some_and(|suffix| suffix.starts_with('/'))
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "This folder is absent from the archive catalog. Refresh or go Up.",
            ));
        }
        let listing = super::children(&self.catalog, location.member());
        for entry in listing.entries {
            check()?;
            emit(ProviderEntry::Virtual(VirtualEntry {
                location: Location::Archive(location.child(&entry.name)?),
                name: entry.name,
                is_dir: entry.is_dir,
                size: entry.size,
            }))?;
        }
        check()?;
        Ok(ListSummary {
            skipped: self.catalog.skipped,
            truncated: self.catalog.truncated || listing.truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::RawEntry;
    use lucis_rover_core::provider::ArchiveLocation;

    #[test]
    fn archive_entries_stay_case_sensitive_read_only_and_bound_to_the_catalog() {
        let path = PathBuf::from(r"C:\native. \sample.zip");
        let provider = ArchiveProvider {
            container: path.clone(),
            catalog: Arc::new(Catalog {
                entries: ["docs/ReadMe", "docs/readme"]
                    .into_iter()
                    .map(|name| RawEntry {
                        name: name.into(),
                        is_dir: false,
                        size: Some(5),
                        modified: None,
                    })
                    .collect(),
                ..Default::default()
            }),
        };
        let location = Location::Archive(ArchiveLocation::root(path).child("docs").unwrap());
        let mut entries = Vec::new();
        provider
            .list(&location, &CancelToken::default(), &mut |entry| {
                entries.push(entry);
                Ok(())
            })
            .unwrap();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            let ProviderEntry::Virtual(entry) = entry else {
                panic!("native mutation target")
            };
            assert!(entry.location.filesystem_path().is_none());
            assert!(!entry.location.capabilities().mutate);
        }
        let wrong = Location::Archive(ArchiveLocation::root("other.zip".into()));
        assert!(
            provider
                .list(&wrong, &CancelToken::default(), &mut |_| panic!(
                    "wrong catalog"
                ))
                .is_err()
        );
        let Location::Archive(folder) = &location else {
            unreachable!()
        };
        let missing = Location::Archive(folder.child("missing").unwrap());
        assert_eq!(
            provider
                .list(&missing, &CancelToken::default(), &mut |_| panic!(
                    "missing folder"
                ))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::NotFound
        );
        let cancel = CancelToken::default();
        cancel.cancel();
        assert!(
            provider
                .list(&location, &cancel, &mut |_| panic!("cancelled listing"))
                .is_err()
        );
        assert_eq!(
            provider
                .list(&location, &CancelToken::default(), &mut |_| {
                    Err(io::Error::new(io::ErrorKind::BrokenPipe, "receiver closed"))
                })
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
