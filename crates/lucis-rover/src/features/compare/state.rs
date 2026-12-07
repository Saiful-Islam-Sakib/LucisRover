//! Feature state and non-rendering logic.

use crate::services::wake::Wake;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
    pub(super) progress: Arc<Progress>,
    pub(super) result: Arc<Mutex<Option<Vec<Item>>>>,
    pub(super) started: Instant,
    pub(super) roots: (PathBuf, PathBuf),
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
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
        self.error = None;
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
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, res, opts, wake) = (progress.clone(), result.clone(), self.opts, wake.clone());
        let (l2, r2) = (l.clone(), r.clone());
        std::thread::spawn(move || {
            if let Some(items) = compare::compare(&l2, &r2, &opts, &p) {
                *res.lock().expect("not poisoned") = Some(items);
                wake.request();
            }
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
            roots: (l, r),
        });
    }

    pub(super) fn poll(&mut self) {
        let Some(scan) = &self.scan else { return };
        let Some(items) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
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
        self.scan = None;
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
