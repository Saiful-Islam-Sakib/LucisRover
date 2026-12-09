//! Confirmed filesystem changes and their effect on an owned scan snapshot.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use lucis_rover_core::path::display_path;
use lucis_rover_ops::names::is_within;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScanUpdate {
    Unchanged,
    Apply,
    Rescan,
    RootRecycled,
}

#[derive(Default)]
pub(crate) struct Recycled {
    paths: HashSet<PathBuf>,
    requested: Vec<PathBuf>,
    uncertain: Vec<PathBuf>,
}

impl Recycled {
    pub(crate) fn new(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            paths: paths.into_iter().collect(),
            requested: Vec::new(),
            uncertain: Vec::new(),
        }
    }

    pub(crate) fn with_requests(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.requested = paths.into_iter().collect();
        self
    }

    pub(crate) fn with_uncertain(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.uncertain = paths.into_iter().collect();
        self
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.paths.iter().map(PathBuf::as_path)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }

    pub(crate) fn removes(&self, path: &Path) -> bool {
        path.ancestors().any(|parent| self.contains(parent))
    }

    pub(crate) fn update_for(
        &self,
        roots: &[PathBuf],
        current: Option<u64>,
        origin: Option<u64>,
    ) -> ScanUpdate {
        if self.uncertain.iter().any(|path| {
            roots.iter().any(|root| {
                path.starts_with(root) || root.starts_with(path) || {
                    let path = display_path(path);
                    let root = display_path(root);
                    is_within(Path::new(&path), Path::new(&root))
                        || is_within(Path::new(&root), Path::new(&path))
                }
            })
        }) {
            return ScanUpdate::Rescan;
        }
        let mut affected = false;
        let mut alias = false;
        for path in self.paths() {
            if roots
                .iter()
                .any(|root| path.starts_with(root) || root.starts_with(path))
            {
                affected = true;
            } else if roots.iter().any(|root| {
                let path = display_path(path);
                let root = display_path(root);
                is_within(Path::new(&path), Path::new(&root))
                    || is_within(Path::new(&root), Path::new(&path))
            }) {
                // Display aliases may justify a refresh, never deletion of cached paths.
                affected = true;
                alias = true;
            }
        }
        if !affected {
            if !self.paths.is_empty()
                && self.requested.iter().any(|path| {
                    roots
                        .iter()
                        .any(|root| path.starts_with(root) || root.starts_with(path))
                })
            {
                // Native receipts may expand 8.3 names. Requests can prompt a rescan only.
                ScanUpdate::Rescan
            } else {
                ScanUpdate::Unchanged
            }
        } else if current.is_none() || current != origin {
            ScanUpdate::Rescan
        } else if roots.iter().any(|root| self.removes(root)) {
            ScanUpdate::RootRecycled
        } else if alias {
            ScanUpdate::Rescan
        } else {
            ScanUpdate::Apply
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncertain_changes_refresh_related_roots_instead_of_erasing_them() {
        let root = PathBuf::from(r"C:\scan");
        for confirmed in [Vec::new(), vec![root.clone()]] {
            let recycled = Recycled::new(confirmed)
                .with_uncertain([root.clone(), PathBuf::from(r"C:\elsewhere")]);
            assert_eq!(
                recycled.update_for(std::slice::from_ref(&root), Some(7), Some(7)),
                ScanUpdate::Rescan
            );
            assert_eq!(
                recycled.update_for(&[PathBuf::from(r"C:\unrelated")], Some(7), Some(7)),
                ScanUpdate::Unchanged
            );
        }
        let recycled = Recycled::default().with_uncertain([PathBuf::from(r"\\?\C:\SCAN\partial")]);
        assert_eq!(
            recycled.update_for(&[root], Some(7), Some(7)),
            ScanUpdate::Rescan
        );
        let requested = PathBuf::from(r"C:\SHORT~1\source.txt");
        let native = PathBuf::from(r"C:\expanded-directory\source.txt");
        assert_eq!(
            Recycled::default()
                .with_uncertain([requested, native.clone()])
                .update_for(&[native.parent().unwrap().to_path_buf()], Some(7), Some(7)),
            ScanUpdate::Rescan
        );
    }

    #[test]
    fn receipts_require_a_related_completed_originating_snapshot() {
        let roots = [PathBuf::from(r"C:\scan")];
        let recycled = Recycled::new([PathBuf::from(r"C:\scan\gone")]);
        assert_eq!(
            recycled.update_for(&roots, Some(7), Some(7)),
            ScanUpdate::Apply
        );
        assert_eq!(
            recycled.update_for(&roots, Some(8), Some(7)),
            ScanUpdate::Rescan
        );
        assert_eq!(
            recycled.update_for(&roots, None, Some(7)),
            ScanUpdate::Rescan
        );
        assert_eq!(
            recycled.update_for(&roots, Some(7), None),
            ScanUpdate::Rescan
        );
        for recycled in [
            Recycled::default(),
            Recycled::new([PathBuf::from(r"C:\scan-other\gone")]),
        ] {
            assert_eq!(
                recycled.update_for(&roots, Some(8), Some(7)),
                ScanUpdate::Unchanged
            );
        }
        let recycled = Recycled::new([PathBuf::from(r"C:\scan")]);
        assert_eq!(
            recycled.update_for(&roots, Some(7), Some(7)),
            ScanUpdate::RootRecycled
        );
        assert_eq!(
            recycled.update_for(&roots, Some(8), Some(7)),
            ScanUpdate::Rescan
        );
    }

    #[test]
    fn case_and_verbatim_aliases_refresh_instead_of_erasing_cached_paths() {
        let roots = [PathBuf::from(r"C:\scan")];
        for path in [r"C:\SCAN\gone", r"\\?\C:\scan\gone"] {
            let recycled = Recycled::new([PathBuf::from(path)]);
            assert_eq!(
                recycled.update_for(&roots, Some(7), Some(7)),
                ScanUpdate::Rescan
            );
            assert!(!recycled.removes(Path::new(r"C:\scan\gone")));
        }
        let root = PathBuf::from(r"C:\LONGFO~1");
        let recycled = Recycled::new([PathBuf::from(r"C:\long-folder\gone")])
            .with_requests([root.join("gone")]);
        assert_eq!(
            recycled.update_for(std::slice::from_ref(&root), Some(7), Some(7)),
            ScanUpdate::Rescan
        );
        assert!(!recycled.removes(&root.join("gone")));
    }

    #[cfg(windows)]
    #[test]
    fn non_unicode_display_collisions_never_remove_a_different_root() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let root = |unit| {
            PathBuf::from(OsString::from_wide(
                &r"C:\scan\".encode_utf16().chain([unit]).collect::<Vec<_>>(),
            ))
        };
        let original = root(0xd800);
        let other = root(0xd801);
        let recycled = Recycled::new([original]);
        assert!(!recycled.removes(&other));
        assert_eq!(
            recycled.update_for(&[other], Some(7), Some(7)),
            ScanUpdate::Rescan
        );
    }
}
