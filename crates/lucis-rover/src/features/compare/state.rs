//! Feature state and non-rendering logic.

use crate::services::{
    tasks::{self, Task},
    wake::Wake,
};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lucis_rover_ops::compare::{self, Item, Mode, Options, Planned, Progress, State};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

/// Quiet time after the last change before the panes are compared again.
pub(super) const SETTLE: Duration = Duration::from_millis(800);

/// Watches both compared folders (with subfolders) so the pane marks follow changes.
pub(super) struct LiveWatch {
    pub(super) roots: (PathBuf, PathBuf),
    pub(super) _watchers: Vec<RecommendedWatcher>,
    pub(super) events: Arc<AtomicU64>,
    pub(super) seen: u64,
    /// When the latest change was noticed; cleared once a fresh compare starts.
    pub(super) dirty_at: Option<Instant>,
}

impl LiveWatch {
    pub(super) fn new(roots: (PathBuf, PathBuf), wake: &Wake) -> Self {
        let events = Arc::new(AtomicU64::new(0));
        let watchers = [&roots.0, &roots.1]
            .into_iter()
            .filter_map(|root| {
                let (events, wake) = (events.clone(), wake.clone());
                let mut w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
                    if r.is_ok_and(|e| e.kind.is_access()) {
                        return;
                    }
                    events.fetch_add(1, Ordering::Relaxed);
                    wake.request_after(SETTLE);
                })
                .ok()?;
                w.watch(root, RecursiveMode::Recursive).ok()?;
                Some(w)
            })
            .collect();
        Self {
            roots,
            _watchers: watchers,
            events,
            seen: 0,
            dirty_at: None,
        }
    }

    /// True once changes have settled and the panes should be compared again.
    pub(super) fn due(&mut self, wake: &Wake) -> bool {
        let n = self.events.load(Ordering::Relaxed);
        if n != self.seen {
            self.seen = n;
            self.dirty_at = Some(Instant::now());
        }
        let Some(at) = self.dirty_at else {
            return false;
        };
        let quiet = at.elapsed();
        if quiet < SETTLE {
            wake.request_after(SETTLE - quiet);
            return false;
        }
        true
    }
}

pub(super) struct Scan {
    task: Task<Option<Vec<Item>>>,
    pub(super) progress: Arc<Progress>,
    pub(super) started: Instant,
    pub(super) roots: (PathBuf, PathBuf),
}

pub(super) struct Preview {
    pub(super) planned: Vec<Planned>,
    pub(super) enabled: Vec<bool>,
}

pub(crate) struct Compare {
    pub(super) left: String,
    pub(super) right: String,
    pub(super) opts: Options,
    pub(super) scan: Option<Scan>,
    /// Roots the current `items` were compared from.
    pub(super) roots: Option<(PathBuf, PathBuf)>,
    pub(super) items: Vec<Item>,
    /// Lower-cased relative path → state, for marking the panes.
    pub(super) index: HashMap<String, State>,
    pub(super) done: Option<(usize, Duration)>,
    pub(super) error: Option<String>,
    pub(crate) window: bool,
    pub(crate) inplace: bool,
    pub(super) show_same: bool,
    pub(super) collapsed: HashSet<PathBuf>,
    pub(super) mode: Mode,
    pub(super) preview: Option<Preview>,
    /// Compare again once the running sync job finishes.
    pub(super) rescan_after_jobs: bool,
    pub(super) live: Option<LiveWatch>,
    /// The running scan was started by a change on disk: keep showing the current marks.
    pub(super) quiet_scan: bool,
}

impl Compare {
    /// A scan the user started (not the quiet refresh after a change).
    pub(crate) fn scanning(&self) -> bool {
        self.scan.is_some() && !self.quiet_scan
    }

    pub(super) fn new(left: Option<PathBuf>, right: Option<PathBuf>) -> Self {
        let s = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
        Self {
            left: s(left),
            right: s(right),
            opts: Options::default(),
            scan: None,
            roots: None,
            items: Vec::new(),
            index: HashMap::new(),
            done: None,
            error: None,
            window: false,
            inplace: false,
            show_same: false,
            collapsed: HashSet::new(),
            mode: Mode::TwoWay,
            preview: None,
            rescan_after_jobs: false,
            live: None,
            quiet_scan: false,
        }
    }

    pub(super) fn start(&mut self, wake: &Wake) {
        let (l, r) = (
            PathBuf::from(self.left.trim()),
            PathBuf::from(self.right.trim()),
        );
        self.preview = None;
        self.quiet_scan = false;
        for (p, which) in [(&l, "left"), (&r, "right")] {
            if p.as_os_str().is_empty() || !p.is_dir() {
                self.error = Some(format!("The {which} folder doesn't exist."));
                self.scan = None;
                return;
            }
        }
        if l == r || l.starts_with(&r) || r.starts_with(&l) {
            self.error = Some("Pick two separate folders (not one inside the other).".into());
            self.scan = None;
            return;
        }
        let opts = self.opts;
        let (l2, r2) = (l.clone(), r.clone());
        self.start_worker((l, r), wake, move |progress| {
            compare::compare(&l2, &r2, &opts, progress)
        });
    }

    fn start_worker(
        &mut self,
        roots: (PathBuf, PathBuf),
        wake: &Wake,
        work: impl FnOnce(&Progress) -> Option<Vec<Item>> + Send + 'static,
    ) {
        self.scan = None;
        self.error = None;
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        match tasks::spawn("folder-compare", wake, progress.cancel.clone(), move || {
            work(&p)
        }) {
            Ok(task) => {
                self.scan = Some(Scan {
                    task,
                    progress,
                    started: Instant::now(),
                    roots,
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
            Some(Ok(Some(items))) => {
                self.done = Some((items.len(), scan.started.elapsed()));
                self.roots = Some(scan.roots.clone());
                self.index = items.iter().map(|i| (key(&i.rel), i.state)).collect();
                // One-sided folders start collapsed: everything inside them says the same thing.
                self.collapsed = items
                    .iter()
                    .filter(|i| i.is_dir() && matches!(i.state, State::LeftOnly | State::RightOnly))
                    .map(|i| i.rel.clone())
                    .collect();
                self.items = items;
            }
            Some(Ok(None)) => {
                self.error = Some("Folder comparison stopped without producing a result.".into());
            }
            Some(Err(error)) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn counts(&self) -> [usize; 5] {
        let mut c = [0; 5];
        for i in self.items.iter().filter(|i| !i.is_dir()) {
            match i.state {
                State::LeftOnly => c[0] += 1,
                State::RightOnly => c[1] += 1,
                State::LeftNewer => c[2] += 1,
                State::RightNewer => c[3] += 1,
                State::Differ | State::Conflict => c[4] += 1,
                State::Same => {}
            }
        }
        c
    }

    pub(super) fn differences(&self) -> usize {
        self.counts().iter().sum()
    }

    /// Shows the window again after a file diff opened from it; compares again if a file was
    /// saved there.
    pub(crate) fn reopen(&mut self, wake: &Wake, rescan: bool) {
        self.window = true;
        if rescan {
            self.start(wake);
        }
    }

    /// The comparison as seen from pane `side` showing `folder`.
    pub(crate) fn view(&self, side: usize, folder: Option<&Path>) -> Option<PaneView<'_>> {
        let (l, r) = self.roots.as_ref().filter(|_| self.inplace)?;
        let root = if side == 0 { l } else { r };
        folder.filter(|f| f.starts_with(root))?;
        Some(PaneView {
            root,
            index: &self.index,
            side,
        })
    }
}

pub(super) fn key(rel: &Path) -> String {
    rel.to_string_lossy().to_lowercase()
}

pub(crate) struct PaneView<'a> {
    pub(super) root: &'a Path,
    pub(super) index: &'a HashMap<String, State>,
    pub(super) side: usize,
}

impl PaneView<'_> {
    pub(crate) fn status(&self, path: &Path) -> Option<(State, usize)> {
        let rel = path.strip_prefix(self.root).ok()?;
        self.index.get(&key(rel)).map(|s| (*s, self.side))
    }
}

/// Rows of the diff tree after filtering and collapsing.
pub(super) fn visible(c: &Compare) -> Vec<usize> {
    let mut out = Vec::new();
    let mut hidden: Option<&Path> = None;
    for (i, it) in c.items.iter().enumerate() {
        if hidden.is_some_and(|h| it.rel.starts_with(h)) {
            continue;
        }
        hidden = None;
        if it.state.is_same() && !c.show_same {
            if it.is_dir() {
                hidden = Some(&it.rel);
            }
            continue;
        }
        out.push(i);
        if it.is_dir() && c.collapsed.contains(&it.rel) {
            hidden = Some(&it.rel);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_ops::compare::Meta;
    use std::sync::mpsc;

    fn roots(name: &str) -> (PathBuf, PathBuf) {
        (
            PathBuf::from(format!(r"C:\{name}\left")),
            PathBuf::from(format!(r"C:\{name}\right")),
        )
    }

    fn finish(compare: &mut Compare) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while compare.scan.is_some() {
            assert!(
                Instant::now() < deadline,
                "folder comparison task timed out"
            );
            compare.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn completed_scan_projects_its_roots_index_counts_and_collapsed_folders() {
        let mut compare = Compare::new(None, None);
        let wanted_roots = roots("current");
        compare.start_worker(wanted_roots.clone(), &Wake::new(|_| {}), |_| {
            Some(vec![
                item("only", true, State::LeftOnly),
                item(r"only\child", false, State::LeftOnly),
                item("peer", false, State::RightOnly),
            ])
        });
        finish(&mut compare);
        assert_eq!(compare.roots, Some(wanted_roots));
        assert_eq!(compare.done.unwrap().0, 3);
        assert_eq!(
            compare.index.get(&key(Path::new(r"only\child"))),
            Some(&State::LeftOnly)
        );
        assert_eq!(compare.counts(), [1, 1, 0, 0, 0]);
        assert!(compare.collapsed.contains(Path::new("only")));
        assert!(compare.error.is_none());
    }

    #[test]
    fn replacing_a_scan_cancels_it_and_cannot_apply_its_late_result() {
        let mut compare = Compare::new(None, None);
        let (old, rx) = mpsc::channel();
        let (notified, notification) = mpsc::channel();
        compare.start_worker(
            roots("old"),
            &Wake::new(move |_| {
                let _ = notified.send(());
            }),
            move |_| rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        );
        let cancel = compare.scan.as_ref().unwrap().progress.cancel.clone();
        let current_roots = roots("current");
        compare.start_worker(current_roots.clone(), &Wake::new(|_| {}), |_| {
            Some(vec![item("current", false, State::LeftOnly)])
        });
        assert!(cancel.is_cancelled());
        finish(&mut compare);
        old.send(Some(vec![item("old", false, State::RightOnly)]))
            .unwrap();
        notification.recv_timeout(Duration::from_secs(3)).unwrap();
        compare.poll();
        assert_eq!(compare.roots, Some(current_roots));
        assert_eq!(compare.items[0].rel, PathBuf::from("current"));
        assert_eq!(compare.counts(), [1, 0, 0, 0, 0]);
    }

    #[test]
    fn quiet_scan_failures_keep_marks_but_report_errors_and_stop_loading() {
        for panicked in [false, true] {
            let mut compare = Compare::new(None, None);
            let old_roots = roots("previous");
            compare.roots = Some(old_roots.clone());
            compare.items = vec![item("previous", false, State::LeftOnly)];
            compare
                .index
                .insert(key(Path::new("previous")), State::LeftOnly);
            compare.start_worker(roots("new"), &Wake::new(|_| {}), move |_| {
                if panicked {
                    panic!("controlled comparison failure");
                }
                None
            });
            compare.quiet_scan = true;
            finish(&mut compare);
            assert_eq!(compare.roots, Some(old_roots));
            assert_eq!(compare.items[0].rel, PathBuf::from("previous"));
            assert_eq!(compare.index.get("previous"), Some(&State::LeftOnly));
            assert!(compare.error.is_some());
            if panicked {
                assert!(compare.error.as_deref().is_some_and(|e| {
                    e.contains("folder-compare") && e.contains("controlled comparison failure")
                }));
            }
        }
    }

    #[test]
    fn pane_marks_are_scoped_to_the_compared_root_and_side() {
        let left = PathBuf::from(r"C:\left");
        let right = PathBuf::from(r"C:\right");
        let mut compare = Compare::new(Some(left.clone()), Some(right.clone()));
        compare.roots = Some((left.clone(), right.clone()));
        compare.inplace = true;
        compare
            .index
            .insert(key(Path::new(r"folder\file.txt")), State::LeftOnly);
        let view = compare.view(0, Some(&left)).expect("compared root");
        assert_eq!(
            view.status(&left.join(r"folder\FILE.txt")),
            Some((State::LeftOnly, 0))
        );
        assert!(view.status(&right.join(r"folder\file.txt")).is_none());
        assert!(compare.view(0, Some(&right)).is_none());
        compare.inplace = false;
        assert!(compare.view(0, Some(&left)).is_none());
    }

    fn item(path: &str, is_dir: bool, state: State) -> Item {
        let meta = Meta {
            is_dir,
            size: 0,
            modified: None,
        };
        Item {
            rel: PathBuf::from(path),
            depth: usize::from(path.contains('\\')),
            left: (state != State::RightOnly).then_some(meta),
            right: (state != State::LeftOnly).then_some(meta),
            state,
        }
    }

    #[test]
    fn filtering_and_collapsing_preserve_sibling_differences() {
        let mut compare = Compare::new(None, None);
        compare.items = vec![
            item("only", true, State::LeftOnly),
            item(r"only\child", false, State::LeftOnly),
            item("same", true, State::Same),
            item(r"same\child", false, State::Same),
            item("only-peer", false, State::RightOnly),
        ];
        compare.collapsed.insert(PathBuf::from("only"));
        assert_eq!(visible(&compare), vec![0, 4]);
        compare.show_same = true;
        assert_eq!(visible(&compare), vec![0, 2, 3, 4]);
        compare.collapsed.clear();
        assert_eq!(visible(&compare), vec![0, 1, 2, 3, 4]);
    }
}
