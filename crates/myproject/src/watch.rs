//! Automatic refresh: watches a tab's folder and reports when it changed.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

/// Minimum time between automatic refreshes, so busy folders (logs, temp) don't refresh constantly.
const MIN_INTERVAL: Duration = Duration::from_millis(400);

pub struct FolderWatch {
    watcher: Option<RecommendedWatcher>,
    path: Option<PathBuf>,
    changed: Arc<AtomicBool>,
    last_refresh: Instant,
    /// Set when the folder can't be watched (some network shares), so the UI can say so.
    pub unavailable: bool,
}

impl FolderWatch {
    pub fn new() -> Self {
        Self {
            watcher: None,
            path: None,
            changed: Arc::new(AtomicBool::new(false)),
            last_refresh: Instant::now(),
            unavailable: false,
        }
    }

    /// Starts watching `path` if it isn't already the watched folder. `None` stops watching.
    pub fn follow(&mut self, path: Option<&Path>, ctx: &egui::Context) {
        if self.path.as_deref() == path {
            return;
        }
        self.watcher = None;
        self.path = path.map(Path::to_path_buf);
        self.changed.store(false, Ordering::SeqCst);
        self.unavailable = false;
        let Some(path) = path else { return };
        let (changed, ctx) = (self.changed.clone(), ctx.clone());
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            // Errors (e.g. buffer overflow) also mean "something changed": refresh to be safe.
            let _ = res;
            if !changed.swap(true, Ordering::SeqCst) {
                ctx.request_repaint_after(MIN_INTERVAL);
            }
        })
        .and_then(|mut w| w.watch(path, RecursiveMode::NonRecursive).map(|_| w));
        match watcher {
            Ok(w) => self.watcher = Some(w),
            Err(_) => self.unavailable = true,
        }
    }

    /// Stops watching (e.g. so a drive can be ejected) until [`Self::follow`] is called again.
    #[allow(dead_code)]
    pub fn release(&mut self) {
        self.watcher = None;
        self.path = None;
    }

    /// True once per burst of changes, rate-limited to [`MIN_INTERVAL`].
    pub fn take_due(&mut self, ctx: &egui::Context) -> bool {
        if !self.changed.load(Ordering::SeqCst) {
            return false;
        }
        let since = self.last_refresh.elapsed();
        if since < MIN_INTERVAL {
            ctx.request_repaint_after(MIN_INTERVAL - since);
            return false;
        }
        self.changed.store(false, Ordering::SeqCst);
        self.last_refresh = Instant::now();
        true
    }
}
