//! Folder sizes for the Size column: worked out on a background thread (newest requests first),
//! cached, and dropped again when our own operations or a refresh may have changed them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lucis_rover_core::path::{is_ftp, is_network, is_page};
use lucis_rover_core::tasks::{CancelToken, Wake};
use lucis_rover_ops::names::is_within;

use crate::app::App;
use crate::settings::ViewMode;

use super::operation_changes::Changes;
use worker::{Request, Worker};

mod worker;

/// Sizes older than this are worked out again when shown (the old value stays until then).
const FRESH: Duration = Duration::from_secs(600);
/// How often the shown folders are checked for missing sizes.
const TICK: Duration = Duration::from_millis(300);
const MAX_CACHED: usize = 100_000;

#[derive(Default)]
pub(crate) struct FolderSizes {
    cache: HashMap<PathBuf, (u64, Instant)>,
    requests: HashMap<PathBuf, Arc<Request>>,
    worker: Option<Worker>,
    failed: bool,
    last_tick: Option<Instant>,
}

impl FolderSizes {
    pub(crate) fn get(&self, p: &Path) -> Option<u64> {
        self.cache.get(p).map(|(bytes, _)| *bytes)
    }

    pub(crate) fn pending(&self, p: &Path) -> bool {
        self.requests.contains_key(p)
    }

    /// Queues the folders in `shown` that have no fresh size; cancels the rest.
    fn want(&mut self, shown: Vec<PathBuf>, wake: &Wake) -> Result<(), String> {
        let wanted: HashSet<_> = shown.iter().cloned().collect();
        self.requests.retain(|path, request| {
            if wanted.contains(path) {
                true
            } else {
                request.cancel.cancel();
                false
            }
        });
        if self.cache.len() > MAX_CACHED {
            self.cache.retain(|path, _| wanted.contains(path));
        }
        if self.failed || self.worker.as_ref().is_some_and(Worker::is_stopping) {
            return Ok(());
        }
        let queue: Vec<_> = shown
            .into_iter()
            .filter(|path| {
                !self.requests.contains_key(path)
                    && self
                        .cache
                        .get(path)
                        .is_none_or(|(_, at)| at.elapsed() > FRESH)
            })
            .collect();
        if queue.is_empty() {
            return Ok(());
        }
        if self.worker.is_none() {
            match Worker::start(wake) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    self.failed = true;
                    return Err(error.to_string());
                }
            }
        }
        let mut batch = Vec::new();
        for path in queue.into_iter().rev() {
            if self.requests.contains_key(&path) {
                continue;
            }
            let request = Arc::new(Request {
                path: path.clone(),
                cancel: CancelToken::default(),
            });
            batch.push(request.clone());
            self.requests.insert(path, request);
        }
        let submitted = self.worker.as_ref().map_or_else(
            || Err("The folder-size worker is unavailable.".to_owned()),
            |worker| worker.submit(batch),
        );
        if let Err(error) = submitted {
            self.stop();
            self.failed = true;
            return Err(error);
        }
        Ok(())
    }

    fn take_results(&mut self) -> (bool, Option<String>) {
        let Some(worker) = &mut self.worker else {
            return (false, None);
        };
        let (done, terminal) = worker.poll();
        let mut changed = false;
        for result in done {
            let request = result.request;
            // Outstanding work retains the Arc, preventing reuse of a replaced request's identity.
            if !request.cancel.is_cancelled()
                && self
                    .requests
                    .get(&request.path)
                    .is_some_and(|current| Arc::ptr_eq(current, &request))
            {
                self.requests.remove(&request.path);
                if let Some(bytes) = result.bytes {
                    self.cache
                        .insert(request.path.clone(), (bytes, Instant::now()));
                }
                changed = true;
            }
        }
        let error = if let Some(terminal) = terminal {
            self.worker = None;
            self.cancel_requests();
            terminal.err().inspect(|_| self.failed = true)
        } else {
            None
        };
        (changed, error)
    }

    fn cancel_requests(&mut self) {
        for request in self.requests.values() {
            request.cancel.cancel();
        }
        self.requests.clear();
    }

    fn stop(&mut self) {
        self.cancel_requests();
        if let Some(worker) = &mut self.worker {
            worker.stop();
        }
        self.failed = false;
    }

    /// Drops sizes `stale` picks; returns them so panes can blank them too.
    fn forget(&mut self, stale: impl Fn(&Path) -> bool) -> HashSet<PathBuf> {
        self.failed = false;
        let gone: HashSet<_> = self
            .cache
            .keys()
            .chain(self.requests.keys())
            .filter(|path| stale(path))
            .cloned()
            .collect();
        self.cache.retain(|p, _| !gone.contains(p));
        self.requests.retain(|path, request| {
            if gone.contains(path) {
                request.cancel.cancel();
                false
            } else {
                true
            }
        });
        self.last_tick = None;
        gone
    }
}

/// Whether folder sizes are worked out for folders in `dir` (local drives only).
fn sized_here(dir: &Path) -> bool {
    !is_page(dir) && !is_network(dir) && !is_ftp(dir)
}

impl App {
    /// Each frame: collects finished sizes, fills them into the panes and queues missing ones.
    pub(crate) fn folder_sizes_tick(&mut self, ctx: &egui::Context) {
        let (arrived, error) = self.services.folder_sizes.take_results();
        if let Some(error) = error {
            self.notify(format!(
                "Folder-size scanning stopped: {error} Refresh to retry."
            ));
        }
        if !self.preferences.settings.folder_sizes {
            self.services.folder_sizes.stop();
            return;
        }
        let due = self
            .services
            .folder_sizes
            .last_tick
            .is_none_or(|t| t.elapsed() >= TICK);
        if !arrived && !due {
            ctx.request_repaint_after(TICK);
            return;
        }
        self.services.folder_sizes.last_tick = Some(Instant::now());
        let mut shown = Vec::new();
        for s in 0..2 {
            if s == 1 && !self.navigation.split {
                continue;
            }
            let tab = self.navigation.sides[s].tabs.active_mut();
            if tab.view != ViewMode::Details
                || !tab.pane.current().is_some_and(sized_here)
                || tab.pane.is_results()
            {
                continue;
            }
            let sizes = &self.services.folder_sizes;
            tab.pane.set_dir_sizes(|p| sizes.get(p));
            let pane = &tab.pane;
            shown.extend(
                (0..pane.len())
                    .map(|i| pane.entry(i))
                    .filter(|e| e.is_dir && !e.is_link)
                    .map(|e| e.path.clone()),
            );
        }
        if let Err(error) = self
            .services
            .folder_sizes
            .want(shown, &crate::ui::repaint::wake(ctx))
        {
            self.notify(format!(
                "Folder-size scanning stopped: {error} Refresh to retry."
            ));
        }
    }

    /// After an operation: sizes of the folders it changed are out of date.
    pub(crate) fn folder_sizes_changed(&mut self, changes: &Changes) {
        let gone = self
            .services
            .folder_sizes
            .forget(|path| changes.affects(path));
        self.blank_sizes(&gone);
    }

    /// F5 in `dir`: everything below it, and the folders above it, are worked out again.
    pub(crate) fn folder_sizes_refresh(&mut self, dir: &Path) {
        let gone = self
            .services
            .folder_sizes
            .forget(|path| is_within(path, dir) || is_within(dir, path));
        self.blank_sizes(&gone);
    }

    fn blank_sizes(&mut self, gone: &HashSet<PathBuf>) {
        if gone.is_empty() {
            return;
        }
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                tab.pane.forget_dir_sizes(|p| gone.contains(p));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    };

    struct Deferred {
        sizes: FolderSizes,
        release: Sender<u64>,
        started: Receiver<PathBuf>,
        wakes: Arc<AtomicUsize>,
        wake: Wake,
    }

    impl Deferred {
        fn new(path: &Path) -> Self {
            let (release, commands) = mpsc::channel();
            let (began, started) = mpsc::channel();
            let wakes = Arc::new(AtomicUsize::new(0));
            let notified = wakes.clone();
            let wake = Wake::new(move |_| {
                notified.fetch_add(1, Ordering::Release);
            });
            let worker = Worker::with_reader(&wake, move |request, cancel| {
                began.send(request.path.clone()).unwrap();
                match commands.recv_timeout(Duration::from_secs(5)) {
                    Ok(bytes) => Some(bytes),
                    Err(RecvTimeoutError::Disconnected)
                        if cancel.is_cancelled() || request.cancel.is_cancelled() =>
                    {
                        None
                    }
                    Err(error) => panic!("controlled size read was not released: {error}"),
                }
            })
            .unwrap();
            let request = Arc::new(Request {
                path: path.to_path_buf(),
                cancel: CancelToken::default(),
            });
            worker.submit(vec![request.clone()]).unwrap();
            assert_eq!(started.recv_timeout(Duration::from_secs(5)).unwrap(), path);
            Self {
                sizes: FolderSizes {
                    requests: HashMap::from([(path.to_path_buf(), request)]),
                    worker: Some(worker),
                    ..FolderSizes::default()
                },
                release,
                started,
                wakes,
                wake,
            }
        }

        fn release(&self, bytes: u64, notifications: usize) {
            self.release.send(bytes).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.wakes.load(Ordering::Acquire) < notifications {
                assert!(Instant::now() < deadline, "the size result did not arrive");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn invalidation_includes_pending_paths() {
        let path = PathBuf::from(r"C:\owned-test\pending");
        let mut deferred = Deferred::new(&path);
        let gone = deferred.sizes.forget(|candidate| candidate == path);
        assert!(gone.contains(&path), "pending work survived invalidation");
        assert!(!deferred.sizes.pending(&path));
        deferred.release(99, 1);
        let (changed, error) = deferred.sizes.take_results();
        assert!(!changed && error.is_none());
        assert_eq!(deferred.sizes.get(&path), None);
    }

    #[test]
    fn an_invalidated_result_cannot_repopulate_the_cache() {
        let path = PathBuf::from(r"C:\owned-test\old-generation");
        let mut deferred = Deferred::new(&path);
        deferred
            .sizes
            .cache
            .insert(path.clone(), (5, Instant::now()));
        deferred.sizes.forget(|candidate| candidate == path);
        deferred
            .sizes
            .want(vec![path.clone()], &deferred.wake)
            .unwrap();
        deferred.release(99, 1);
        let (changed, error) = deferred.sizes.take_results();
        assert!(!changed && error.is_none());
        assert_eq!(
            deferred.sizes.get(&path),
            None,
            "an old worker restored stale data"
        );
        assert!(deferred.sizes.pending(&path));
        assert_eq!(
            deferred
                .started
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            path
        );
        deferred.release(7, 2);
        let (changed, error) = deferred.sizes.take_results();
        assert!(changed && error.is_none());
        assert_eq!(deferred.sizes.get(&path), Some(7));
        assert!(!deferred.sizes.pending(&path));
    }

    #[test]
    fn results_for_folders_no_longer_wanted_are_ignored() {
        let path = PathBuf::from(r"C:\owned-test\left-the-pane");
        let mut deferred = Deferred::new(&path);
        deferred.sizes.want(Vec::new(), &deferred.wake).unwrap();
        deferred.release(99, 1);
        let (changed, error) = deferred.sizes.take_results();
        assert!(!changed && error.is_none());
        assert_eq!(deferred.sizes.get(&path), None);
        assert!(!deferred.sizes.pending(&path));
    }

    #[test]
    fn newly_visible_requests_take_priority_and_keep_listing_order() {
        let previous = Path::new(r"C:\owned-test\previous");
        let first = PathBuf::from(r"C:\owned-test\first");
        let second = PathBuf::from(r"C:\owned-test\second");
        let mut deferred = Deferred::new(previous);
        deferred
            .sizes
            .want(vec![first.clone(), second.clone()], &deferred.wake)
            .unwrap();
        deferred.release(99, 1);
        assert_eq!(
            deferred
                .started
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            first
        );
        deferred.release(10, 2);
        assert_eq!(
            deferred
                .started
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            second
        );
        deferred.release(20, 3);
        let (changed, error) = deferred.sizes.take_results();
        assert!(changed && error.is_none());
        assert_eq!(deferred.sizes.get(previous), None);
        assert_eq!(deferred.sizes.get(&first), Some(10));
        assert_eq!(deferred.sizes.get(&second), Some(20));
    }

    #[test]
    fn queued_size_survives_a_late_worker_failure_with_an_explicit_error() {
        let panicked = Arc::new(AtomicBool::new(false));
        let worker_panicked = panicked.clone();
        let wake = Wake::new(move |delay| {
            if delay.is_zero() && !worker_panicked.swap(true, Ordering::AcqRel) {
                panic!("size result wake failed");
            }
        });
        let worker = Worker::with_reader(&wake, |_, _| Some(17)).unwrap();
        let path = PathBuf::from(r"C:\owned-test\completed");
        let request = Arc::new(Request {
            path: path.clone(),
            cancel: CancelToken::default(),
        });
        worker.submit(vec![request.clone()]).unwrap();
        let mut sizes = FolderSizes {
            worker: Some(worker),
            requests: HashMap::from([(path.clone(), request)]),
            ..FolderSizes::default()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let error = loop {
            if let (_, Some(error)) = sizes.take_results() {
                break error;
            }
            assert!(Instant::now() < deadline, "the failed worker did not exit");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(panicked.load(Ordering::Acquire));
        assert!(error.contains("folder-sizes") && error.contains("size result wake failed"));
        assert_eq!(sizes.get(&path), Some(17));
        assert!(!sizes.pending(&path) && sizes.worker.is_none() && sizes.failed);
    }

    #[test]
    fn stopping_keeps_ownership_until_exit_and_discards_late_reads() {
        let path = PathBuf::from(r"C:\owned-test\stopping");
        let mut deferred = Deferred::new(&path);
        deferred.sizes.stop();
        assert!(deferred.sizes.worker.is_some());
        deferred.release(99, 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while deferred.sizes.worker.is_some() {
            let (_, error) = deferred.sizes.take_results();
            assert!(error.is_none(), "{error:?}");
            assert!(Instant::now() < deadline, "the stopped worker did not exit");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(deferred.sizes.get(&path), None);
        assert!(!deferred.sizes.pending(&path));
    }
}
