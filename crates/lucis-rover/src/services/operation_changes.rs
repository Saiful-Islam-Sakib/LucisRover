//! Conservative refresh scopes, never evidence that a path was deleted or replaced.

use lucis_rover_core::pane::Pane;
use lucis_rover_ops::{
    exec::Report,
    names::{path_key, same_path},
    step::Step,
};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Changes {
    paths: HashMap<Vec<u8>, PathBuf>,
    ancestors: HashSet<Vec<u8>>,
}

impl Changes {
    pub(crate) fn from_steps(steps: &[Step]) -> Self {
        let mut changes = Self::default();
        for step in steps {
            step.visit_paths(|path| changes.include(path));
        }
        changes
    }

    pub(crate) fn include(&mut self, path: &Path) {
        if let Entry::Vacant(entry) = self.paths.entry(path_key(path)) {
            entry.insert(path.to_path_buf());
            self.ancestors.extend(path.ancestors().map(path_key));
        }
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.paths.values().map(PathBuf::as_path)
    }

    pub(crate) fn include_report(&mut self, report: &Report) {
        for step in report.undo.iter().chain(&report.remaining) {
            step.visit_paths(|path| self.include(path));
        }
        for path in report
            .results
            .iter()
            .chain(&report.uncertain_trash)
            .chain(&report.uncertain_copy)
            .chain(&report.uncertain_paths)
        {
            self.include(path);
        }
    }

    pub(crate) fn affects(&self, path: &Path) -> bool {
        self.ancestors.contains(&path_key(path))
            || path
                .ancestors()
                .any(|ancestor| self.paths.contains_key(&path_key(ancestor)))
    }

    pub(crate) fn refresh_pane(&self, pane: &mut Pane, results: &[PathBuf], select_results: bool) {
        let Some(directory) = pane
            .current()
            .filter(|directory| !pane.is_results() && self.affects(directory))
        else {
            return;
        };
        let selected: Vec<_> = results
            .iter()
            .filter(|path| select_results && path.parent().is_some_and(|p| same_path(p, directory)))
            .cloned()
            .collect();
        if selected.is_empty() {
            pane.refresh();
        } else {
            pane.refresh_selecting(&selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_core::pane::LoadState;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-operation-refresh-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                eprintln!(
                    "Owned refresh fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(pane.state(), LoadState::Loading) {
            assert!(Instant::now() < deadline, "listing did not complete");
            pane.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            matches!(pane.state(), LoadState::Ready { .. }),
            "{:?}",
            pane.state()
        );
    }

    #[test]
    fn unconfirmed_changes_reload_actual_entries_without_erasing_or_selecting_them() {
        for kind in 0..3 {
            let temp = Temp::new();
            let existing = temp.0.join("existing");
            fs::write(&existing, b"old").unwrap();
            let mut pane = Pane::new(|| {});
            pane.navigate(temp.0.clone());
            wait(&mut pane);
            pane.select_all();
            fs::write(&existing, b"foreign replacement bytes").unwrap();
            let foreign = temp.0.join("foreign");
            fs::write(&foreign, b"keep foreign bytes").unwrap();
            let paths = vec![existing.clone(), foreign.clone()];
            let report = match kind {
                0 => Report {
                    uncertain_trash: paths,
                    ..Report::default()
                },
                1 => Report {
                    uncertain_copy: paths,
                    ..Report::default()
                },
                _ => Report {
                    uncertain_paths: paths,
                    ..Report::default()
                },
            };
            let mut changes = Changes::default();
            changes.include_report(&report);
            changes.refresh_pane(&mut pane, &report.results, true);
            wait(&mut pane);
            assert_eq!(pane.len(), 2);
            assert_eq!(pane.entry(pane.find(&existing).unwrap()).size, Some(25));
            assert_eq!(
                pane.selected_entries().map(|e| &e.path).collect::<Vec<_>>(),
                vec![&existing]
            );
            assert_eq!(fs::read(foreign).unwrap(), b"keep foreign bytes");
        }
    }

    #[test]
    fn confirmed_outputs_select_only_in_the_visible_pane() {
        let temp = Temp::new();
        let original = temp.0.join("original");
        let created = temp.0.join("created");
        fs::write(&original, b"original").unwrap();
        let mut visible = Pane::new(|| {});
        let mut background = Pane::new(|| {});
        for pane in [&mut visible, &mut background] {
            pane.navigate(temp.0.clone());
            wait(pane);
            pane.select_all();
        }
        fs::write(&created, b"created").unwrap();
        let report = Report {
            results: vec![created.clone()],
            ..Report::default()
        };
        let mut changes = Changes::default();
        changes.include_report(&report);
        changes.refresh_pane(&mut visible, &report.results, true);
        changes.refresh_pane(&mut background, &report.results, false);
        wait(&mut visible);
        wait(&mut background);
        assert_eq!(
            visible
                .selected_entries()
                .map(|e| &e.path)
                .collect::<Vec<_>>(),
            vec![&created]
        );
        assert_eq!(
            background
                .selected_entries()
                .map(|e| &e.path)
                .collect::<Vec<_>>(),
            vec![&original]
        );
    }

    #[test]
    fn requested_permanent_deletion_refreshes_without_an_inverse_or_output() {
        let temp = Temp::new();
        let gone = temp.0.join("gone");
        fs::write(&gone, b"remove only this fixture").unwrap();
        let mut pane = Pane::new(|| {});
        pane.navigate(temp.0.clone());
        wait(&mut pane);
        fs::remove_file(&gone).unwrap();
        let changes = Changes::from_steps(&[Step::Delete(gone)]);
        changes.refresh_pane(&mut pane, &[], true);
        wait(&mut pane);
        assert!(pane.is_empty());
    }

    #[test]
    fn refresh_scopes_cover_ancestors_descendants_and_native_aliases_only() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let native = Path::new(r"C:\scope").join(OsString::from_wide(&[0xd800]));
        let changes = Changes::from_steps(&[Step::Delete(native.clone())]);
        for path in [
            Path::new(r"C:\scope"),
            Path::new(r"\\?\c:\SCOPE"),
            Path::new(r"C:\"),
            native.as_path(),
        ] {
            assert!(changes.affects(path), "{path:?}");
        }
        assert!(changes.affects(&native.join("child")));
        assert!(!changes.affects(&Path::new(r"C:\scope").join("\u{fffd}")));
        assert!(!changes.affects(Path::new(r"C:\scope-other")));
    }
}
