//! Folder sizes for the Size column: worked out on a background thread (newest requests first),
//! cached, and dropped again when our own operations or a refresh may have changed them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lucis_rover_core::path::{is_ftp, is_network, is_page};
use lucis_rover_ops::{du, step::Step};

use crate::app::App;
use crate::settings::ViewMode;

/// Sizes older than this are worked out again when shown (the old value stays until then).
const FRESH: Duration = Duration::from_secs(600);
/// How often the shown folders are checked for missing sizes.
const TICK: Duration = Duration::from_millis(300);
const MAX_CACHED: usize = 100_000;

enum Slot {
    Pending,
    Done(u64, Instant),
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Vec<PathBuf>>,
    ready: Condvar,
    /// Folders still on screen; work on anything else stops.
    wanted: Mutex<HashSet<PathBuf>>,
    results: Mutex<Vec<(PathBuf, Option<u64>)>>,
}

#[derive(Default)]
pub(crate) struct FolderSizes {
    cache: HashMap<PathBuf, Slot>,
    shared: Arc<Shared>,
    started: bool,
    last_tick: Option<Instant>,
}

impl FolderSizes {
    pub(crate) fn get(&self, p: &Path) -> Option<u64> {
        match self.cache.get(p) {
            Some(Slot::Done(s, _)) => Some(*s),
            _ => None,
        }
    }

    pub(crate) fn pending(&self, p: &Path) -> bool {
        matches!(self.cache.get(p), Some(Slot::Pending))
    }

    fn start(&mut self, ctx: &egui::Context) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let (sh, ctx) = (self.shared.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("folder-sizes".into())
            .spawn(move || {
                loop {
                    let dir = {
                        let mut q = sh.queue.lock().unwrap();
                        loop {
                            if let Some(d) = q.pop() {
                                break d;
                            }
                            q = sh.ready.wait(q).unwrap();
                        }
                    };
                    let stop = || !sh.wanted.lock().unwrap().contains(&dir);
                    let size = du::folder_size(&dir, &stop);
                    sh.results.lock().unwrap().push((dir, size));
                    ctx.request_repaint();
                }
            })
            .expect("spawn folder-size thread");
    }

    /// Queues the folders in `shown` that have no fresh size; cancels the rest.
    fn want(&mut self, shown: Vec<PathBuf>, ctx: &egui::Context) {
        let mut queue = Vec::new();
        for p in &shown {
            let stale = match self.cache.get(p) {
                None => true,
                Some(Slot::Done(_, at)) => at.elapsed() > FRESH,
                Some(Slot::Pending) => false,
            };
            if stale {
                queue.push(p.clone());
            }
        }
        let wanted: HashSet<PathBuf> = shown.into_iter().collect();
        // Folders that left the screen before they were done start over next time.
        self.cache
            .retain(|p, s| !matches!(s, Slot::Pending) || wanted.contains(p));
        if self.cache.len() > MAX_CACHED {
            self.cache.clear();
        }
        for p in &queue {
            if !matches!(self.cache.get(p), Some(Slot::Done(..))) {
                self.cache.insert(p.clone(), Slot::Pending);
            }
        }
        let mut q = self.shared.queue.lock().unwrap();
        q.retain(|p| wanted.contains(p) && !queue.contains(p));
        // Last in, first out: the listing's first folders are popped first.
        q.extend(queue.into_iter().rev());
        *self.shared.wanted.lock().unwrap() = wanted;
        if !q.is_empty() {
            drop(q);
            self.start(ctx);
            self.shared.ready.notify_one();
        }
    }

    /// Takes finished sizes; true if any arrived.
    fn take_results(&mut self) -> bool {
        let done: Vec<_> = self.shared.results.lock().unwrap().drain(..).collect();
        let any = !done.is_empty();
        for (p, size) in done {
            match size {
                Some(s) => {
                    self.cache.insert(p, Slot::Done(s, Instant::now()));
                }
                None => {
                    if matches!(self.cache.get(&p), Some(Slot::Pending)) {
                        self.cache.remove(&p);
                    }
                }
            }
        }
        any
    }

    /// Drops sizes `stale` picks; returns them so panes can blank them too.
    fn forget(&mut self, stale: impl Fn(&Path) -> bool) -> HashSet<PathBuf> {
        let gone: HashSet<PathBuf> = self
            .cache
            .iter()
            .filter(|(p, s)| matches!(s, Slot::Done(..)) && stale(p))
            .map(|(p, _)| p.clone())
            .collect();
        self.cache.retain(|p, _| !gone.contains(p));
        gone
    }
}

/// Whether folder sizes are worked out for folders in `dir` (local drives only).
fn sized_here(dir: &Path) -> bool {
    !is_page(dir) && !is_network(dir) && !is_ftp(dir)
}

/// Every folder containing a path a step touched.
fn touched_ancestors(steps: &[Step]) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    let mut add = |p: &Path| {
        for a in p.ancestors().skip(1) {
            if !out.insert(a.to_path_buf()) {
                break;
            }
        }
    };
    for s in steps {
        match s {
            Step::MkDir(p) | Step::RemoveDirIfEmpty(p) | Step::Delete(p) | Step::Unlink(p) => {
                add(p)
            }
            Step::MakeLink { link, .. } => add(link),
            Step::Copy { src, dst, .. } | Step::Move { src, dst, .. } | Step::Link { src, dst } => {
                add(src);
                add(dst);
            }
            Step::MoveOwned { src, dst, .. } => {
                add(&src.path);
                add(dst);
            }
            Step::FinishMove { src, dst, .. } => {
                add(&src.path);
                add(&dst.path);
            }
            Step::Trash(paths) => paths.iter().for_each(|p| add(p)),
            Step::TrashOwned(files) => files.iter().for_each(|file| add(&file.path)),
            Step::Restore(tickets) => tickets.iter().for_each(|t| add(&t.original)),
        }
    }
    out
}

impl App {
    /// Each frame: collects finished sizes, fills them into the panes and queues missing ones.
    pub(crate) fn folder_sizes_tick(&mut self, ctx: &egui::Context) {
        if !self.settings.folder_sizes {
            return;
        }
        let arrived = self.folder_sizes.take_results();
        let due = self
            .folder_sizes
            .last_tick
            .is_none_or(|t| t.elapsed() >= TICK);
        if !arrived && !due {
            ctx.request_repaint_after(TICK);
            return;
        }
        self.folder_sizes.last_tick = Some(Instant::now());
        let mut shown = Vec::new();
        for s in 0..2 {
            if s == 1 && !self.split {
                continue;
            }
            let tab = self.sides[s].tabs.active_mut();
            if tab.view != ViewMode::Details
                || !tab.pane.current().is_some_and(sized_here)
                || tab.pane.is_results()
            {
                continue;
            }
            let sizes = &self.folder_sizes;
            tab.pane.set_dir_sizes(|p| sizes.get(p));
            let pane = &tab.pane;
            shown.extend(
                (0..pane.len())
                    .map(|i| pane.entry(i))
                    .filter(|e| e.is_dir && !e.is_link)
                    .map(|e| e.path.clone()),
            );
        }
        self.folder_sizes.want(shown, ctx);
    }

    /// After an operation: sizes of the folders it changed are out of date.
    pub(crate) fn folder_sizes_changed(&mut self, steps: &[Step]) {
        if !self.settings.folder_sizes || steps.is_empty() {
            return;
        }
        let dirs = touched_ancestors(steps);
        let gone = self.folder_sizes.forget(|p| dirs.contains(p));
        self.blank_sizes(&gone);
    }

    /// F5 in `dir`: everything below it, and the folders above it, are worked out again.
    pub(crate) fn folder_sizes_refresh(&mut self, dir: &Path) {
        let gone = self
            .folder_sizes
            .forget(|p| p.starts_with(dir) || dir.starts_with(p));
        self.blank_sizes(&gone);
    }

    fn blank_sizes(&mut self, gone: &HashSet<PathBuf>) {
        if gone.is_empty() {
            return;
        }
        for side in &mut self.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.forget_dir_sizes(|p| gone.contains(p));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touched_folders_include_every_ancestor() {
        let steps = [
            Step::Delete(PathBuf::from(r"C:\a\b\c.txt")),
            Step::MkDir(PathBuf::from(r"D:\x\y")),
        ];
        let got = touched_ancestors(&steps);
        for p in [r"C:\a\b", r"C:\a", r"C:\", r"D:\x", r"D:\"] {
            assert!(got.contains(Path::new(p)), "{p}");
        }
        assert!(!got.contains(Path::new(r"D:\x\y")));
    }
}
