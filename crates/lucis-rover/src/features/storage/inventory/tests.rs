use super::*;
use lucis_rover_storage::{BusKind, Disk, Health, MediaKind, PartitionStyle};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

fn sample(number: u32) -> Snapshot {
    Snapshot {
        disks: vec![Disk {
            number,
            device_id: format!("TEST\\DISK{number}"),
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Nvme,
            media: MediaKind::Unknown,
            removable: false,
            size: 1024,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (0, 1024),
            partitions: Vec::new(),
            health: Health::Unknown,
            image: None,
        }],
        volumes: Vec::new(),
        mappings: Vec::new(),
        diagnostics: Vec::new(),
        volume_map_incomplete: false,
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "Storage query did not settle");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish(storage: &mut Storage) -> Vec<String> {
    let mut notices = Vec::new();
    until(|| {
        notices.extend(storage.poll_inventory());
        !storage.inventory_running()
    });
    notices
}

#[test]
fn partial_inventory_facts_and_diagnostics_survive_until_a_successful_rescan() {
    let mut storage = Storage::default();
    let wake = Wake::new(|_| {});
    storage.refresh_inventory_using(
        &wake,
        |_| {
            let mut snapshot = sample(17);
            snapshot.diagnostics.push(lucis_rover_storage::ReadIssue {
                source: "WMI disk inventory".into(),
                kind: lucis_rover_storage::ReadIssueKind::Unavailable,
                detail: "injected WMI failure".into(),
            });
            Some(snapshot)
        },
        |_| Ok(Vec::new()),
    );
    let notices = finish(&mut storage);
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 17);
    assert!(
        storage
            .inventory_error()
            .unwrap()
            .contains("injected WMI failure")
    );
    assert_eq!(notices.len(), 1);
    storage.refresh_inventory_using(&wake, |_| Some(sample(18)), |_| Ok(Vec::new()));
    assert!(finish(&mut storage).is_empty());
    assert!(storage.inventory_error().is_none());
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 18);
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn held_wake(
    fail: bool,
) -> (
    Wake,
    mpsc::Receiver<()>,
    Release,
    Arc<OnceLock<thread::ThreadId>>,
) {
    let released = Arc::new(AtomicBool::new(false));
    let release = Release(released.clone());
    let worker = Arc::new(OnceLock::new());
    let held_worker = worker.clone();
    let (tx, rx) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if held_worker.get() == Some(&thread::current().id()) {
            tx.send(()).unwrap();
            until(|| released.load(Ordering::Acquire));
            assert!(!fail, "late inventory wake failed");
        }
    });
    (wake, rx, release, worker)
}

fn held_snapshot(
    worker: Arc<OnceLock<thread::ThreadId>>,
    number: u32,
) -> impl FnOnce(&CancelToken) -> Option<Snapshot> + Send + 'static {
    move |_| {
        worker.set(thread::current().id()).unwrap();
        Some(sample(number))
    }
}

#[test]
fn independent_reads_coalesce_refreshes_and_reject_obsolete_same_device_snapshots() {
    let mut storage = Storage {
        snap: Some(sample(9)),
        ..Storage::default()
    };
    let (wake, returned, release, worker) = held_wake(false);
    assert!(
        storage
            .refresh_inventory_using(&wake, held_snapshot(worker, 1), |_| Ok(vec![
                "first".into()
            ]))
            .is_empty()
    );
    returned.recv_timeout(WAIT).unwrap();
    until(|| {
        assert!(storage.poll_inventory().is_empty());
        !storage.distributions_loading()
    });
    assert!(storage.inventory_loading());
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 9);
    assert_eq!(storage.selected_distro.as_deref(), Some("first"));
    let unstarted = Arc::new(AtomicUsize::new(0));
    let calls = unstarted.clone();
    let wake = Wake::new(|_| {});
    assert!(
        storage
            .refresh_inventory_using(
                &wake,
                move |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Some(sample(2))
                },
                |_| Ok(vec!["obsolete".into()]),
            )
            .is_empty()
    );
    assert!(
        storage
            .refresh_inventory_using(
                &wake,
                |_| Some(sample(3)),
                |_| Ok(vec!["fresh".into(), "first".into()]),
            )
            .is_empty()
    );
    assert!(storage.poll_inventory().is_empty());
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 9);
    drop(release);
    assert!(finish(&mut storage).is_empty());
    assert_eq!(unstarted.load(Ordering::Relaxed), 0);
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 3);
    assert_eq!(storage.wsl_distros, ["fresh", "first"]);
    assert_eq!(storage.selected_distro.as_deref(), Some("first"));
}

#[test]
fn native_and_distribution_failures_are_explicit_and_refresh_can_recover() {
    let mut storage = Storage {
        snap: Some(sample(9)),
        wsl_distros: vec!["old".into()],
        selected_distro: Some("old".into()),
        ..Storage::default()
    };
    let wake = Wake::new(|_| {});
    assert!(
        storage
            .refresh_inventory_using(
                &wake,
                |_| panic!("injected native inventory failure"),
                |_| Err("injected distribution failure".into()),
            )
            .is_empty()
    );
    let notices = finish(&mut storage);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("injected native inventory failure"));
    assert!(storage.inventory_error().unwrap().contains("out of date"));
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 9);
    assert_eq!(
        storage.wsl_error.as_deref(),
        Some("injected distribution failure")
    );
    assert!(storage.wsl_distros.is_empty() && storage.selected_distro.is_none());
    assert!(
        storage
            .refresh_inventory_using(&wake, |_| Some(sample(10)), |_| Ok(vec!["new".into()]))
            .is_empty()
    );
    assert!(finish(&mut storage).is_empty());
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 10);
    assert_eq!(storage.selected_distro.as_deref(), Some("new"));
    assert!(storage.inventory_error().is_none() && storage.wsl_error.is_none());
}

#[test]
fn current_late_failures_keep_returned_inventory_but_retired_snapshots_stay_rejected() {
    for retire in [false, true] {
        let mut storage = Storage {
            snap: Some(sample(9)),
            ..Storage::default()
        };
        let (wake, returned, release, worker) = held_wake(true);
        assert!(
            storage
                .refresh_inventory_using(&wake, held_snapshot(worker, 1), |_| Ok(Vec::new()))
                .is_empty()
        );
        returned.recv_timeout(WAIT).unwrap();
        if retire {
            storage.close_inventory();
        }
        assert!(storage.poll_inventory().is_empty());
        assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 9);
        assert!(storage.inventory_running());
        drop(release);
        let notices = finish(&mut storage);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("late inventory wake failed"));
        assert_eq!(notices[0].contains("retired"), retire);
        assert_eq!(storage.inventory_error().is_none(), retire);
        assert_eq!(
            storage.snap.as_ref().unwrap().disks[0].number,
            if retire { 9 } else { 1 }
        );
        assert!(storage.poll_inventory().is_empty());
    }
}

#[test]
fn normal_close_and_keep_running_retain_actual_exit_and_cancel_the_original_read() {
    let mut storage = Storage::default();
    storage.close_inventory();
    assert!(!storage.changed_inventory());
    assert!(storage.resume_inventory());
    let (wake, returned, release, worker) = held_wake(false);
    let (started, read) = mpsc::channel();
    assert!(
        storage
            .refresh_inventory_using(&wake, held_snapshot(worker, 1), move |cancel| {
                started.send(()).unwrap();
                until(|| cancel.is_cancelled());
                Err("cancelled discovery".into())
            },)
            .is_empty()
    );
    returned.recv_timeout(WAIT).unwrap();
    read.recv_timeout(WAIT).unwrap();
    storage.close_inventory();
    assert!(storage.inventory_running());
    assert_eq!(
        storage
            .refresh_inventory_using(
                &Wake::new(|_| {}),
                |_| panic!("new native work was accepted while closing"),
                |_| panic!("new WSL work was accepted while closing"),
            )
            .len(),
        1
    );
    assert!(storage.poll_inventory().is_empty());
    assert!(storage.snap.is_none());
    assert!(storage.resume_inventory());
    assert!(!storage.resume_inventory());
    assert!(
        storage
            .refresh_inventory_using(
                &Wake::new(|_| {}),
                |_| Some(sample(2)),
                |_| Ok(vec!["resumed".into()]),
            )
            .is_empty()
    );
    assert!(storage.poll_inventory().is_empty());
    assert!(storage.snap.is_none());
    drop(release);
    assert!(finish(&mut storage).is_empty());
    assert_eq!(storage.snap.as_ref().unwrap().disks[0].number, 2);
    assert_eq!(storage.selected_distro.as_deref(), Some("resumed"));
    assert!(storage.wsl_error.is_none());
}

#[test]
fn missing_inventory_finishes_with_retry_diagnostics_instead_of_an_infinite_spinner() {
    let mut storage = Storage::default();
    assert!(
        storage
            .refresh_inventory_using(&Wake::new(|_| {}), |_| None, |_| Ok(Vec::new()))
            .is_empty()
    );
    let notices = finish(&mut storage);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("stopped without a result"));
    assert!(storage.snap.is_none() && storage.inventory_error().is_some());
}
