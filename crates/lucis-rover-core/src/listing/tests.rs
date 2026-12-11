use super::*;
use std::{
    fs,
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn providers_stop_on_cancel_or_receiver_failure_and_refuse_virtual_paths() {
    use crate::provider::{ArchiveLocation, FilesystemProvider, Location, LocationProvider};
    let temp = Temp::new("provider");
    fs::write(temp.0.join("file"), b"owned").unwrap();
    let location = Location::Filesystem(temp.0.clone());
    let cancel = CancelToken::default();
    cancel.cancel();
    assert_eq!(
        FilesystemProvider
            .list(&location, &cancel, &mut |_| panic!(
                "emitted after cancellation"
            ))
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::Interrupted
    );
    let mut emitted = 0;
    let error = FilesystemProvider
        .list(&location, &CancelToken::default(), &mut |_| {
            emitted += 1;
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "owned receiver closed",
            ))
        })
        .err()
        .unwrap();
    assert_eq!(emitted, 1);
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    let archive = Location::Archive(ArchiveLocation::root(temp.0.join("file.zip")));
    assert_eq!(
        FilesystemProvider
            .list(&archive, &CancelToken::default(), &mut |_| panic!(
                "virtual native entry"
            ))
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::Unsupported
    );
}

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "LucisRover-list-{tag}-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(crate::path::os_path(&self.0)).unwrap();
    }
}

fn collect(lister: &mut Lister, id: RequestId) -> (Vec<Entry>, Option<FsError>) {
    let mut entries = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match lister.try_recv() {
            Some(ev) if ev.id() != id => panic!("a retired listing delivered output"),
            Some(ListEvent::Batch { entries: e, .. }) => entries.extend(e),
            Some(ListEvent::Done { .. }) => return (entries, None),
            Some(ListEvent::Failed { error, .. }) => return (entries, Some(error)),
            None => thread::sleep(Duration::from_millis(2)),
        }
    }
    panic!("listing timed out");
}

fn listed() -> Listed {
    Listed {
        skipped: 0,
        elapsed: Duration::ZERO,
    }
}

#[test]
fn lists_and_reports_errors() {
    let temp = Temp::new("entries");
    let dir = &temp.0;
    fs::create_dir(dir.join("sub")).unwrap();
    for i in 0..600 {
        fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
    }
    let mut lister = Lister::new(|| {});
    let id = lister.request(dir.clone()).unwrap();
    let (entries, err) = collect(&mut lister, id);
    assert!(err.is_none());
    assert_eq!(entries.len(), 601);
    assert!(entries.iter().any(|e| e.is_dir && e.display_name == "sub"));

    let id = lister.request(dir.join("sub")).unwrap();
    let (entries, err) = collect(&mut lister, id);
    assert!(entries.is_empty() && err.is_none());

    let id = lister.request(dir.join("missing")).unwrap();
    let (_, err) = collect(&mut lister, id);
    assert_eq!(err.unwrap().kind, crate::error::FsErrorKind::NotFound);

    let id = lister.request(dir.join("f1.txt")).unwrap();
    let (_, err) = collect(&mut lister, id);
    assert_eq!(err.unwrap().kind, crate::error::FsErrorKind::NotADirectory);
}

#[test]
fn non_filesystem_providers_are_refused_with_their_reason() {
    let mut lister = Lister::new(|| {});
    for (path, reason) in [
        (crate::path::this_pc(), "drawn by the app"),
        (crate::path::server_path("nas"), "drawn by the app"),
        (PathBuf::from("ftp://host/dir"), "Windows Explorer"),
    ] {
        let id = lister.request(path.clone()).unwrap();
        let (entries, err) = collect(&mut lister, id);
        let err = err.expect("a page or FTP address was listed as a folder");
        assert!(entries.is_empty());
        assert!(err.detail.contains(reason), "{path:?}: {}", err.detail);
    }
}

#[test]
fn a_wake_panic_reports_failure_instead_of_leaving_a_listing_in_progress() {
    let temp = Temp::new("wake");
    fs::write(temp.0.join("owned.txt"), b"owned").unwrap();
    let owner = thread::current().id();
    let mut lister = Lister::new(move || {
        if thread::current().id() != owner {
            panic!("owned listing wake failure");
        }
    });
    let id = lister.request(temp.0.clone()).unwrap();
    let (entries, error) = collect(&mut lister, id);
    assert_eq!(entries.len(), 1);
    assert!(
        error.is_some_and(|error| error.detail.contains("owned listing wake failure")),
        "the listing stopped without reporting its worker failure"
    );
    assert!(lister.current.is_none());
}

#[test]
fn replacing_a_listing_cancels_the_old_request_and_discards_its_late_output() {
    let temp = Temp::new("replace");
    let file = temp.0.join("current.txt");
    fs::write(&file, b"current").unwrap();
    let entry = Entry::from_path(&file).unwrap();
    let mut lister = Lister::new(|| {});
    let (started, observed) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let old = lister
        .start(temp.0.clone(), move |tx, cancel, _| {
            started.send(cancel).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(tx.send(Vec::new()).is_err());
            Ok(listed())
        })
        .unwrap();
    let cancel = observed.recv_timeout(Duration::from_secs(5)).unwrap();
    let current = lister
        .start(temp.0.clone(), move |tx, _, _| {
            tx.send(vec![entry]).unwrap();
            Ok(listed())
        })
        .unwrap();
    assert_ne!(old, current);
    assert!(cancel.is_cancelled());
    release.send(()).unwrap();
    let (entries, error) = collect(&mut lister, current);
    assert!(error.is_none());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, file);
}

#[test]
fn terminal_output_waits_for_actual_exit_and_follows_every_queued_batch() {
    let temp = Temp::new("exit");
    let file = temp.0.join("owned.txt");
    fs::write(&file, b"owned").unwrap();
    let entry = Entry::from_path(&file).unwrap();
    let gate = Arc::new(Barrier::new(2));
    let worker_gate = gate.clone();
    let (queued, observed) = mpsc::channel();
    let mut lister = Lister {
        current: None,
        wake: Wake::new(move |delay| {
            if delay.is_zero() {
                queued.send(()).unwrap();
                worker_gate.wait();
            }
        }),
    };
    let id = lister
        .start(temp.0.clone(), move |tx, _, _| {
            tx.send(vec![entry.clone()]).unwrap();
            tx.send(vec![entry]).unwrap();
            Ok(listed())
        })
        .unwrap();
    observed.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = lister.try_recv();
    let second = lister.try_recv();
    let terminal = lister.try_recv();
    gate.wait();
    assert!(matches!(first, Some(ListEvent::Batch { .. })));
    assert!(matches!(second, Some(ListEvent::Batch { .. })));
    assert!(terminal.is_none());
    let (entries, error) = collect(&mut lister, id);
    assert!(entries.is_empty() && error.is_none());
}

#[test]
fn retiring_a_backpressured_request_releases_its_worker_without_draining_old_data() {
    let temp = Temp::new("backpressure");
    let file = temp.0.join("owned.txt");
    fs::write(&file, b"owned").unwrap();
    let entry = Entry::from_path(&file).unwrap();
    let (sent, received) = mpsc::channel();
    let (exited, exit) = mpsc::channel();
    let mut lister = Lister::new(|| {});
    lister
        .start(temp.0.clone(), move |tx, cancel, _| {
            for index in 0..QUEUED_BATCHES + 2 {
                if tx.send(vec![entry.clone()]).is_err() {
                    exited.send(cancel.is_cancelled()).unwrap();
                    return Ok(listed());
                }
                sent.send(index).unwrap();
            }
            panic!("the pending listing queue was not bounded");
        })
        .unwrap();
    for index in 0..QUEUED_BATCHES {
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            index
        );
    }
    assert!(received.try_recv().is_err());
    lister.cancel();
    assert!(exit.recv_timeout(Duration::from_secs(5)).unwrap());
    assert!(lister.try_recv().is_none());
}

#[cfg(windows)]
#[test]
fn lists_folders_with_special_names() {
    use crate::path::os_path;
    let temp = Temp::new("special");
    let dir = temp.0.join("dot.");
    fs::create_dir(os_path(&dir)).unwrap();
    fs::write(os_path(&dir.join("CON")), b"x").unwrap();
    let mut lister = Lister::new(|| {});
    let id = lister.request(dir.clone()).unwrap();
    let (entries, err) = collect(&mut lister, id);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, dir.join("CON"));
    assert!(Entry::from_path(&entries[0].path).is_ok_and(|e| e.size == Some(1)));
}
