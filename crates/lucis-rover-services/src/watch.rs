//! Debounced filesystem change notifications for a single directory.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

const MIN_INTERVAL: Duration = Duration::from_millis(400);

pub struct FolderWatch {
    watcher: Option<RecommendedWatcher>,
    path: Option<PathBuf>,
    changed: Arc<AtomicBool>,
    last_refresh: Instant,
    /// Set when the folder can't be watched (for example, on some network shares).
    pub unavailable: bool,
}

pub enum WatchPoll {
    Idle,
    Wait(Duration),
    Changed,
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

    /// Starts watching `path` if it isn't already watched. `None` stops watching.
    pub fn follow(&mut self, path: Option<&Path>, wake: impl Fn(Duration) + Send + Sync + 'static) {
        if self.path.as_deref() == path {
            return;
        }
        self.watcher = None;
        self.path = path.map(Path::to_path_buf);
        self.changed.store(false, Ordering::SeqCst);
        self.unavailable = false;
        let Some(path) = path else { return };
        let changed = self.changed.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            // Watcher errors (for example, an overflow) also require a conservative refresh.
            let _ = res;
            if !changed.swap(true, Ordering::SeqCst) {
                wake(MIN_INTERVAL);
            }
        })
        .and_then(|mut watcher| {
            watcher
                .watch(path, RecursiveMode::NonRecursive)
                .map(|_| watcher)
        });
        match watcher {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(_) => self.unavailable = true,
        }
    }

    /// Stops watching (e.g. so a drive can be ejected) until [`Self::follow`] is called again.
    pub fn release(&mut self) {
        self.watcher = None;
        self.path = None;
    }

    /// Returns whether a debounced change is ready, or the remaining wait before it is.
    pub fn take_due(&mut self) -> WatchPoll {
        if !self.changed.load(Ordering::SeqCst) {
            return WatchPoll::Idle;
        }
        let since = self.last_refresh.elapsed();
        if since < MIN_INTERVAL {
            return WatchPoll::Wait(MIN_INTERVAL - since);
        }
        self.changed.store(false, Ordering::SeqCst);
        self.last_refresh = Instant::now();
        WatchPoll::Changed
    }
}

impl Default for FolderWatch {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, AtomicUsize},
        time::{SystemTime, UNIX_EPOCH},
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
                "lucis-folder-watch-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("Owned folder-watch fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn change_notifications_are_coalesced_until_the_rate_limit_expires() {
        let mut watch = FolderWatch::new();
        assert!(matches!(watch.take_due(), WatchPoll::Idle));

        watch.changed.store(true, Ordering::SeqCst);
        assert!(matches!(watch.take_due(), WatchPoll::Wait(delay) if delay <= MIN_INTERVAL));

        watch.last_refresh = Instant::now() - MIN_INTERVAL;
        assert!(matches!(watch.take_due(), WatchPoll::Changed));
        assert!(matches!(watch.take_due(), WatchPoll::Idle));
    }

    #[test]
    fn following_the_same_path_keeps_the_current_watcher_state() {
        let mut watch = FolderWatch::new();
        watch.unavailable = true;
        watch.path = Some(PathBuf::from("same"));

        watch.follow(Some(Path::new("same")), |_| {});

        assert!(watch.unavailable);
        assert_eq!(watch.path.as_deref(), Some(Path::new("same")));
    }

    #[test]
    fn filesystem_changes_wake_the_owner_and_become_pollable() {
        let temp = Temp::new();
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_count_on_event = wake_count.clone();
        let mut watch = FolderWatch::new();
        watch.follow(Some(&temp.0), move |_| {
            wake_count_on_event.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!watch.unavailable);

        fs::write(temp.0.join("created.txt"), b"owned").unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let changed = loop {
            if Instant::now() >= deadline {
                break false;
            }
            match watch.take_due() {
                WatchPoll::Idle => std::thread::sleep(Duration::from_millis(10)),
                WatchPoll::Wait(delay) => std::thread::sleep(delay.min(Duration::from_millis(50))),
                WatchPoll::Changed => break true,
            }
        };
        assert!(changed, "filesystem change did not become pollable");
        assert!(wake_count.load(Ordering::SeqCst) > 0);
    }
}
