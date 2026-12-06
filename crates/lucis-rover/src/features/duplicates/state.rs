//! Feature state and non-rendering logic.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lucis_rover_ops::dups::{self, Group, Options, Progress};

use crate::services::wake::Wake;

pub(super) const MIN_SIZES: [(&str, u64); 6] = [
    ("Any size", 1),
    ("1 KB or larger", 1 << 10),
    ("100 KB or larger", 100 << 10),
    ("1 MB or larger", 1 << 20),
    ("10 MB or larger", 10 << 20),
    ("100 MB or larger", 100 << 20),
];

pub(super) struct Scan {
    pub(super) progress: Arc<Progress>,
    pub(super) result: Arc<Mutex<Option<Vec<Group>>>>,
    pub(super) started: Instant,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct DupFinder {
    pub(super) roots: Vec<PathBuf>,
    pub(super) min_size: usize,
    pub(super) include_hidden: bool,
    pub(super) scan: Option<Scan>,
    /// Set once a scan has finished: (files looked at, time taken).
    pub(super) done: Option<(u64, Duration)>,
    pub(super) groups: Vec<Group>,
    pub(super) marked: Vec<Vec<bool>>,
    /// Bytes sent to the Recycle Bin from this dialog.
    pub(super) freed: u64,
}

impl DupFinder {
    pub(super) fn start(&mut self, wake: &Wake) {
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let opts = Options {
            min_size: MIN_SIZES[self.min_size].1,
            include_hidden: self.include_hidden,
        };
        let (p, r, roots, wake) = (
            progress.clone(),
            result.clone(),
            self.roots.clone(),
            wake.clone(),
        );
        std::thread::spawn(move || {
            let groups = dups::find(&roots, &opts, &p);
            if !p.cancel.load(Ordering::Relaxed) {
                *r.lock().expect("not poisoned") = Some(groups);
                wake.request();
            }
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
        });
        self.done = None;
        self.freed = 0;
        self.groups.clear();
        self.marked.clear();
    }

    pub(super) fn poll(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        let Some(groups) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
        let files = scan.progress.files_seen.load(Ordering::Relaxed);
        self.done = Some((files, scan.started.elapsed()));
        self.marked = groups.iter().map(|g| vec![false; g.files.len()]).collect();
        self.groups = groups;
        self.scan = None;
        self.keep(Keep::Newest);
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

    pub(super) fn remove(&mut self, gone: &[PathBuf]) {
        for (g, m) in self.groups.iter_mut().zip(&mut self.marked) {
            let mut i = 0;
            while i < g.files.len() {
                if gone.contains(&g.files[i].path) {
                    self.freed += g.size;
                    g.files.remove(i);
                    m.remove(i);
                } else {
                    i += 1;
                }
            }
        }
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
    use std::time::UNIX_EPOCH;

    fn finder() -> DupFinder {
        DupFinder {
            roots: Vec::new(),
            min_size: 0,
            include_hidden: false,
            scan: None,
            done: None,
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
        finder.remove(&[PathBuf::from("long-copy"), PathBuf::from("not-in-group")]);
        assert_eq!(finder.marked_paths(), vec![PathBuf::from("b")]);
        assert_eq!(finder.freed, 10);
        finder.remove(&[PathBuf::from("b")]);
        assert!(finder.groups.is_empty());
        assert!(finder.marked.is_empty());
        assert_eq!(finder.freed, 20);
    }
}
