//! Feature state and non-rendering logic.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use lucis_rover_ops::dups::{self, Group, Options, Progress};

use crate::services::{
    scan_receipts::{Recycled, ScanUpdate},
    tasks::{self, Task},
    wake::Wake,
};

pub(super) const MIN_SIZES: [(&str, u64); 6] = [
    ("Any size", 1),
    ("1 KB or larger", 1 << 10),
    ("100 KB or larger", 100 << 10),
    ("1 MB or larger", 1 << 20),
    ("10 MB or larger", 10 << 20),
    ("100 MB or larger", 100 << 20),
];

pub(super) struct Scan {
    task: Task<Vec<Group>>,
    pub(super) progress: Arc<Progress>,
    pub(super) started: Instant,
}

pub(crate) struct DupFinder {
    pub(super) roots: Vec<PathBuf>,
    pub(super) min_size: usize,
    pub(super) include_hidden: bool,
    pub(super) scan: Option<Scan>,
    /// Set once a scan has finished: (files looked at, time taken).
    pub(super) done: Option<(u64, Duration)>,
    pub(super) snapshot: Option<u64>,
    pub(super) error: Option<String>,
    pub(super) groups: Vec<Group>,
    pub(super) marked: Vec<Vec<bool>>,
    /// Bytes sent to the Recycle Bin from this dialog.
    pub(super) freed: u64,
}

impl DupFinder {
    pub(crate) fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    pub(super) fn start(&mut self, wake: &Wake) {
        let opts = Options {
            min_size: MIN_SIZES[self.min_size].1,
            include_hidden: self.include_hidden,
        };
        let roots = self.roots.clone();
        self.start_worker(wake, move |progress| dups::find(&roots, &opts, progress));
    }

    fn start_worker(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&Progress) -> Vec<Group> + Send + 'static,
    ) {
        self.scan = None;
        self.done = None;
        self.snapshot = None;
        self.error = None;
        self.freed = 0;
        self.groups.clear();
        self.marked.clear();
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        match tasks::spawn("duplicates", wake, progress.cancel.clone(), move || {
            work(&p)
        }) {
            Ok(task) => {
                self.scan = Some(Scan {
                    task,
                    progress,
                    started: Instant::now(),
                });
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(mut scan) = self.scan.take() else {
            return;
        };
        match scan.task.try_take() {
            None => self.scan = Some(scan),
            Some(Ok(groups)) => {
                let files = scan.progress.files_seen.load(Ordering::Relaxed);
                self.done = Some((files, scan.started.elapsed()));
                self.snapshot = Some(scan.task.generation());
                self.marked = groups.iter().map(|g| vec![false; g.files.len()]).collect();
                self.groups = groups;
                self.keep(Keep::Newest);
            }
            Some(Err(error)) => self.error = Some(error.to_string()),
        }
    }

    pub(crate) fn snapshot(&self) -> Option<u64> {
        if self.scan.is_none() && self.error.is_none() {
            self.snapshot
        } else {
            None
        }
    }

    pub(super) fn stop(&mut self) {
        self.scan = None;
        self.done = Some((0, Duration::ZERO));
        self.snapshot = None;
    }

    pub(crate) fn confirm_recycled(
        &mut self,
        recycled: &Recycled,
        origin: Option<u64>,
        wake: &Wake,
    ) -> bool {
        match self.recycled(recycled, origin) {
            ScanUpdate::Rescan => self.start(wake),
            ScanUpdate::RootRecycled => return true,
            ScanUpdate::Unchanged | ScanUpdate::Apply => {}
        }
        false
    }

    fn recycled(&mut self, recycled: &Recycled, origin: Option<u64>) -> ScanUpdate {
        let update = recycled.update_for(&self.roots, self.snapshot(), origin);
        if update == ScanUpdate::Apply {
            self.remove(recycled);
        }
        update
    }

    /// Ticks every file except the one `rule` keeps in each group.
    pub(super) fn keep(&mut self, rule: Keep) {
        for (g, marks) in self.groups.iter().zip(&mut self.marked) {
            let keep = match rule {
                Keep::None => {
                    marks.iter_mut().for_each(|m| *m = false);
                    continue;
                }
                Keep::Newest => (0..g.files.len()).max_by_key(|&i| g.files[i].modified),
                Keep::Oldest => (0..g.files.len()).min_by_key(|&i| g.files[i].modified),
                Keep::ShortestPath => {
                    (0..g.files.len()).min_by_key(|&i| (g.files[i].path.as_os_str().len(), i))
                }
            };
            for (i, m) in marks.iter_mut().enumerate() {
                *m = Some(i) != keep;
            }
        }
    }

    pub(super) fn marked_paths(&self) -> Vec<PathBuf> {
        self.groups
            .iter()
            .zip(&self.marked)
            .flat_map(|(g, m)| {
                g.files
                    .iter()
                    .zip(m)
                    .filter(|(_, m)| **m)
                    .map(|(f, _)| f.path.clone())
            })
            .collect()
    }

    /// Groups where every copy is ticked: deleting would lose the file entirely.
    pub(super) fn all_marked_groups(&self) -> usize {
        self.marked.iter().filter(|m| m.iter().all(|&x| x)).count()
    }

    fn remove(&mut self, gone: &Recycled) {
        let mut freed = 0;
        for (g, m) in self.groups.iter_mut().zip(&mut self.marked) {
            let (mut read, mut kept) = (0, 0);
            let size = g.size;
            g.files.retain(|file| {
                let marked = m[read];
                read += 1;
                if gone.removes(&file.path) {
                    freed += size;
                    false
                } else {
                    m[kept] = marked;
                    kept += 1;
                    true
                }
            });
            m.truncate(kept);
        }
        self.freed += freed;
        let keep: Vec<bool> = self.groups.iter().map(|g| g.files.len() > 1).collect();
        let mut it = keep.iter();
        self.groups.retain(|_| *it.next().expect("same length"));
        let mut it = keep.iter();
        self.marked.retain(|_| *it.next().expect("same length"));
    }

    pub(super) fn display(&self, p: &Path) -> String {
        self.roots
            .iter()
            .find_map(|r| p.strip_prefix(r).ok())
            .map(|rel| rel.display().to_string())
            .unwrap_or_else(|| p.display().to_string())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Keep {
    Newest,
    Oldest,
    ShortestPath,
    None,
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_ops::dups::DupFile;
    use std::{sync::mpsc, time::UNIX_EPOCH};

    fn finder() -> DupFinder {
        DupFinder {
            roots: Vec::new(),
            min_size: 0,
            include_hidden: false,
            scan: None,
            done: None,
            snapshot: None,
            error: None,
            groups: vec![Group {
                size: 10,
                files: [("long-copy", 2), ("a", 2), ("b", 1)]
                    .into_iter()
                    .map(|(path, modified)| DupFile {
                        path: PathBuf::from(path),
                        modified: Some(UNIX_EPOCH + Duration::from_secs(modified)),
                    })
                    .collect(),
            }],
            marked: vec![vec![false; 3]],
            freed: 0,
        }
    }

    fn finish(finder: &mut DupFinder) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while finder.scan.is_some() {
            assert!(Instant::now() < deadline, "duplicate task timed out");
            finder.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn completed_scan_projects_groups_counts_and_default_keep_rule() {
        let mut finder = finder();
        let groups = finder.groups.clone();
        finder.start_worker(&Wake::new(|_| {}), move |progress| {
            progress.files_seen.store(3, Ordering::Relaxed);
            groups
        });
        assert!(finder.groups.is_empty() && finder.marked.is_empty());
        assert!(finder.snapshot().is_none());
        finish(&mut finder);
        assert_eq!(finder.done.unwrap().0, 3);
        assert!(finder.snapshot().is_some());
        assert_eq!(
            finder.marked_paths(),
            vec![PathBuf::from("long-copy"), PathBuf::from("b")]
        );
        assert!(finder.error.is_none());
    }

    #[test]
    fn retiring_scan_cancels_without_accepting_a_late_result() {
        let mut finder = finder();
        let (result, rx) = mpsc::channel();
        let (notified, notification) = mpsc::channel();
        finder.start_worker(
            &Wake::new(move |_| {
                let _ = notified.send(());
            }),
            move |_| rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        );
        let progress = finder.scan.as_ref().unwrap().progress.clone();
        finder.scan = None;
        assert!(progress.cancel.is_cancelled());
        result.send(Vec::new()).unwrap();
        notification.recv_timeout(Duration::from_secs(3)).unwrap();
        finder.poll();
        assert!(finder.groups.is_empty() && finder.marked.is_empty());
        assert!(finder.done.is_none() && finder.error.is_none());
    }

    #[test]
    fn worker_panic_is_not_an_empty_success_or_a_permanent_scan() {
        let mut finder = finder();
        finder.start_worker(&Wake::new(|_| {}), |_| {
            panic!("controlled duplicate failure")
        });
        finish(&mut finder);
        assert!(finder.done.is_none());
        assert!(finder.groups.is_empty() && finder.marked.is_empty());
        assert!(finder.error.as_deref().is_some_and(
            |e| e.contains("duplicates") && e.contains("controlled duplicate failure")
        ));
    }

    #[test]
    fn keep_rules_preserve_one_copy_with_deterministic_ties() {
        for (rule, wanted) in [
            (Keep::Newest, vec!["long-copy", "b"]),
            (Keep::Oldest, vec!["long-copy", "a"]),
            (Keep::ShortestPath, vec!["long-copy", "b"]),
            (Keep::None, Vec::new()),
        ] {
            let mut finder = finder();
            finder.keep(rule);
            assert_eq!(
                finder.marked_paths(),
                wanted.into_iter().map(PathBuf::from).collect::<Vec<_>>()
            );
            assert_eq!(finder.all_marked_groups(), 0);
        }
    }

    #[test]
    fn deleting_reported_copies_keeps_marks_and_space_accounting_aligned() {
        let mut finder = finder();
        finder.marked[0].fill(true);
        assert_eq!(finder.all_marked_groups(), 1);
        finder.keep(Keep::Newest);
        finder.remove(&Recycled::new([
            PathBuf::from("long-copy"),
            PathBuf::from("not-in-group"),
        ]));
        assert_eq!(finder.marked_paths(), vec![PathBuf::from("b")]);
        assert_eq!(finder.freed, 10);
        finder.remove(&Recycled::new([PathBuf::from("b")]));
        assert!(finder.groups.is_empty());
        assert!(finder.marked.is_empty());
        assert_eq!(finder.freed, 20);
    }

    fn completed_finder() -> DupFinder {
        let mut finder = finder();
        let root = PathBuf::from(r"C:\scan");
        for file in &mut finder.groups[0].files {
            file.path = root.join(&file.path);
        }
        finder.roots = vec![root];
        finder.snapshot = Some(7);
        finder.keep(Keep::Newest);
        finder
    }

    #[test]
    fn only_current_confirmed_copies_change_groups_and_freed_bytes() {
        let mut finder = completed_finder();
        let marked = finder.marked_paths();
        assert_eq!(
            finder.recycled(&Recycled::default(), Some(7)),
            ScanUpdate::Unchanged
        );
        let recycled = Recycled::new([PathBuf::from(r"C:\scan\long-copy")]);
        assert_eq!(finder.recycled(&recycled, None), ScanUpdate::Rescan);
        assert_eq!(finder.marked_paths(), marked);
        assert_eq!(finder.freed, 0);
        assert_eq!(finder.recycled(&recycled, Some(7)), ScanUpdate::Apply);
        assert_eq!(finder.freed, 10);
        assert_eq!(finder.marked_paths(), vec![PathBuf::from(r"C:\scan\b")]);
    }

    #[test]
    fn delayed_receipts_refresh_new_snapshots_and_close_only_the_original_root() {
        let mut finder = completed_finder();
        finder.snapshot = Some(8);
        let root = Recycled::new(finder.roots.clone());
        assert_eq!(finder.recycled(&root, Some(7)), ScanUpdate::Rescan);
        assert_eq!(finder.groups[0].files.len(), 3);
        assert_eq!(finder.freed, 0);
        assert_eq!(finder.recycled(&root, Some(8)), ScanUpdate::RootRecycled);
    }
}
