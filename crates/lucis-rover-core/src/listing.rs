use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{entry::Entry, error::FsError};

pub type RequestId = u64;

#[derive(Debug)]
pub enum ListEvent {
    Batch {
        id: RequestId,
        entries: Vec<Entry>,
    },
    /// `skipped` counts entries whose metadata couldn't be read.
    Done {
        id: RequestId,
        skipped: usize,
        elapsed: Duration,
    },
    Failed {
        id: RequestId,
        error: FsError,
    },
}

impl ListEvent {
    pub fn id(&self) -> RequestId {
        match self {
            Self::Batch { id, .. } | Self::Done { id, .. } | Self::Failed { id, .. } => *id,
        }
    }
}

/// Lists directories on background threads and streams results in batches.
///
/// Only the most recent request stays alive: older workers stop at the next entry,
/// and callers should drop any event whose id isn't the one they're waiting for.
pub struct Lister {
    tx: Sender<ListEvent>,
    rx: Receiver<ListEvent>,
    latest: Arc<AtomicU64>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Lister {
    /// `wake` is called whenever events are available (e.g. to request a UI repaint).
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            latest: Arc::new(AtomicU64::new(0)),
            wake: Arc::new(wake),
        }
    }

    pub fn request(&self, path: PathBuf) -> RequestId {
        let id = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, latest, wake) = (self.tx.clone(), self.latest.clone(), self.wake.clone());
        thread::Builder::new()
            .name(format!("list-{id}"))
            .spawn(move || list(id, path, &tx, &latest, &*wake))
            .expect("spawn listing thread");
        id
    }

    /// Cancels whatever is in flight without starting anything new.
    pub fn cancel(&self) {
        self.latest.fetch_add(1, Ordering::SeqCst);
    }

    pub fn try_recv(&self) -> Option<ListEvent> {
        self.rx.try_recv().ok()
    }
}

fn list(
    id: RequestId,
    path: PathBuf,
    tx: &Sender<ListEvent>,
    latest: &AtomicU64,
    wake: &(dyn Fn() + Send + Sync),
) {
    let start = Instant::now();
    let alive = || latest.load(Ordering::SeqCst) == id;
    let send = |ev| {
        if tx.send(ev).is_ok() {
            wake();
        }
    };
    let iter = match fs::read_dir(crate::path::os_path(&path)) {
        Ok(it) => it,
        Err(e) => {
            if alive() {
                send(ListEvent::Failed {
                    id,
                    error: FsError::from_io(&path, &e),
                });
            }
            return;
        }
    };
    let mut batch = Vec::with_capacity(256);
    let mut last_flush = Instant::now();
    let mut first = true;
    let mut skipped = 0;
    for item in iter {
        if !alive() {
            return;
        }
        match item.and_then(|de| Entry::from_dir_entry_in(&de, &path)) {
            Ok(e) => batch.push(e),
            Err(_) => skipped += 1,
        }
        // Flush the first batch early so something appears immediately, then in larger chunks.
        let limit = if first { 256 } else { 8192 };
        if batch.len() >= limit
            || (!batch.is_empty() && last_flush.elapsed() > Duration::from_millis(50))
        {
            send(ListEvent::Batch {
                id,
                entries: std::mem::take(&mut batch),
            });
            last_flush = Instant::now();
            first = false;
        }
    }
    if alive() {
        if !batch.is_empty() {
            send(ListEvent::Batch { id, entries: batch });
        }
        send(ListEvent::Done {
            id,
            skipped,
            elapsed: start.elapsed(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(lister: &Lister, id: RequestId) -> (Vec<Entry>, Option<FsError>) {
        let mut entries = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match lister.try_recv() {
                Some(ev) if ev.id() != id => {}
                Some(ListEvent::Batch { entries: e, .. }) => entries.extend(e),
                Some(ListEvent::Done { .. }) => return (entries, None),
                Some(ListEvent::Failed { error, .. }) => return (entries, Some(error)),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("listing timed out");
    }

    #[test]
    fn lists_and_reports_errors() {
        let dir = std::env::temp_dir().join(format!("mp-list-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        for i in 0..600 {
            fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
        }
        let lister = Lister::new(|| {});
        let id = lister.request(dir.clone());
        let (entries, err) = collect(&lister, id);
        assert!(err.is_none());
        assert_eq!(entries.len(), 601);
        assert!(entries.iter().any(|e| e.is_dir && e.display_name == "sub"));

        let id = lister.request(dir.join("missing"));
        let (_, err) = collect(&lister, id);
        assert_eq!(err.unwrap().kind, crate::error::FsErrorKind::NotFound);

        let id = lister.request(dir.join("f1.txt"));
        let (_, err) = collect(&lister, id);
        assert_eq!(err.unwrap().kind, crate::error::FsErrorKind::NotADirectory);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn lists_folders_with_special_names() {
        use crate::path::os_path;
        let base = std::env::temp_dir().join(format!("mp-list-special-{}", std::process::id()));
        let dir = base.join("dot.");
        fs::create_dir_all(os_path(&dir)).unwrap();
        fs::write(os_path(&dir.join("CON")), b"x").unwrap();
        let lister = Lister::new(|| {});
        let id = lister.request(dir.clone());
        let (entries, err) = collect(&lister, id);
        assert!(err.is_none(), "{err:?}");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, dir.join("CON"));
        assert!(Entry::from_path(&entries[0].path).is_ok_and(|e| e.size == Some(1)));
        fs::remove_dir_all(os_path(&base)).unwrap();
    }
}
