use super::state::PluginState;
use crate::services::tasks::Wake;
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Fixture(pub(super) PathBuf);

impl Fixture {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-plugin-work-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    pub(super) fn plugin(&self, id: &str) {
        let dir = self.0.join(id);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            format!("id = '{id}'\nname = '{id}'"),
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(lucis_rover_ops::osfs::os_path(&self.0)) {
            if thread::panicking() {
                eprintln!("Owned plugin worker fixture cleanup failed: {error}");
            } else {
                panic!("Owned plugin worker fixture cleanup failed: {error}");
            }
        }
    }
}

pub(super) fn held_wake(fail: bool) -> (Wake, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let owner = thread::current().id();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(!fail, "late plugin worker wake failure");
        }
    });
    (wake, ready_rx, release_tx)
}

pub(super) fn finish_discovery(state: &mut PluginState) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(state.poll_discovery().notices);
        if !state.discovery_running() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Plugin discovery did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}
