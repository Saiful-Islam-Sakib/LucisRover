use super::*;
use crate::services::stores::config::Configuration;
use lucis_rover_storage::{BusKind, Health, MediaKind, PartitionStyle, parttype::PartType};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

fn eject_request(letter: char) -> Request {
    Request::Eject(crate::winstorage::EjectTarget {
        letter,
        number: 7,
        device_id: "TEST\\DISK7".into(),
    })
}

#[test]
fn saved_linux_mounts_do_not_follow_reused_disk_or_partition_numbers() {
    let target = target();
    let record = LinuxMount::at(&target, false, false);

    let mut replacement_disk = target.disk.clone();
    replacement_disk.device_id = r"TEST\REPLACED".into();
    assert!(!record.on_disk(&replacement_disk));

    let mut replacement_partition = target.clone();
    replacement_partition.partition.offset += 512;
    assert!(!record.matches(&replacement_partition));
    replacement_partition = target;
    replacement_partition.partition.length += 512;
    assert!(!record.matches(&replacement_partition));
}

#[test]
fn a_record_whose_partition_is_gone_can_be_forgotten_and_then_stops_blocking_the_disk() {
    let target = target();
    let record = LinuxMount::at(&target, false, true);
    let mut storage = Storage {
        linux_mounts: vec![record.clone()],
        ..Storage::default()
    };
    let present = Snapshot {
        disks: vec![target.disk.clone()],
        ..Snapshot::default()
    };
    assert!(storage.orphaned_linux_records(&present).is_empty());
    let mut wiped = target.disk.clone();
    wiped.partitions.clear();
    let gone = Snapshot {
        disks: vec![wiped],
        ..Snapshot::default()
    };
    assert_eq!(
        storage.orphaned_linux_records(&gone),
        std::slice::from_ref(&record)
    );
    let eject = Request::Eject(crate::winstorage::EjectTarget {
        letter: 'E',
        number: target.disk.number,
        device_id: target.disk.device_id.clone(),
    });
    assert!(storage.ensure_action_allowed(&eject).is_err());
    storage.forget_linux_record(&record).unwrap();
    assert!(storage.linux_mounts.is_empty() && storage.persistence_pending());
    assert!(storage.forget_linux_record(&record).is_err());
}

#[test]
fn delayed_disk_changes_and_ejects_are_blocked_by_saved_physical_identity_without_a_snapshot() {
    let target = target();
    let storage = Storage {
        linux_mounts: vec![LinuxMount::at(&target, false, false)],
        ..Storage::default()
    };
    let same_disk = Request::Helper(HelperAction::InitializeDisk {
        disk: lucis_rover_storage::helper::DiskRef {
            number: target.disk.number,
            size: target.disk.size,
            device_id: target.disk.device_id.clone(),
        },
    });
    assert!(storage.ensure_action_allowed(&same_disk).is_err());
    assert!(
        storage
            .ensure_action_allowed(&Request::Eject(crate::winstorage::EjectTarget {
                letter: 'E',
                number: target.disk.number,
                device_id: target.disk.device_id.clone(),
            }))
            .is_err()
    );

    let reused_number = Request::Helper(HelperAction::InitializeDisk {
        disk: lucis_rover_storage::helper::DiskRef {
            number: target.disk.number,
            size: target.disk.size,
            device_id: r"TEST\REPLACED".into(),
        },
    });
    assert!(storage.ensure_action_allowed(&reused_number).is_ok());
}

#[test]
fn unconfirmed_disks_without_serials_are_not_silently_dropped_from_restart_state() {
    let mut target = target();
    target.disk.serial.clear();
    let mut storage = Storage {
        mounts_dirty: true,
        linux_mounts: vec![LinuxMount::at(&target, false, true)],
        ..Storage::default()
    };
    let mut saved = Vec::new();
    storage
        .persist_mounts_using(|contents| {
            saved = contents.clone();
            Ok(())
        })
        .unwrap();
    let restarted = Storage::from_saved(saved);
    assert_eq!(restarted.linux_mounts.len(), 1);
    assert!(
        restarted.linux_mounts[0].uncertain && restarted.linux_mounts[0].disk_serial.is_empty()
    );
    let mutation = Request::Linux {
        target: Box::new(target),
        operation: LinuxOperation::Mount(false),
    };
    assert!(
        restarted
            .ensure_action_allowed(&mutation)
            .unwrap_err()
            .contains("Check mount")
    );
}

#[test]
fn disk_changes_cannot_bypass_an_unresolved_linux_partition_on_the_same_disk() {
    for uncertain in [false, true] {
        let target = target();
        let mut storage = Storage {
            snap: Some(Snapshot {
                disks: vec![target.disk.clone()],
                ..Snapshot::default()
            }),
            ..Storage::default()
        };
        storage
            .linux_mounts
            .push(LinuxMount::at(&target, false, uncertain));
        let mut other = target.clone();
        other.partition.number = 2;
        let other_partition = Request::Linux {
            target: Box::new(other),
            operation: LinuxOperation::Mount(false),
        };
        assert_eq!(
            storage.ensure_action_allowed(&other_partition).is_err(),
            uncertain
        );
        let disk_change = Request::Helper(HelperAction::InitializeDisk {
            disk: lucis_rover_storage::helper::DiskRef {
                number: target.disk.number,
                size: target.disk.size,
                device_id: target.disk.device_id.clone(),
            },
        });
        assert!(
            storage
                .ensure_action_allowed(&disk_change)
                .unwrap_err()
                .contains("unmount Linux")
        );
        assert!(
            storage
                .ensure_action_allowed(&linux(LinuxOperation::Check))
                .is_ok()
        );
    }
}

fn target() -> LinuxTarget {
    let partition = Partition {
        number: 1,
        offset: 0,
        length: 900,
        ptype: PartType::Mbr(0x83),
        name: "owned fake".into(),
        probed: None,
    };
    LinuxTarget {
        disk: Disk {
            number: 3,
            device_id: "TEST\\DISK3".into(),
            model: "owned fake".into(),
            serial: "fake-serial".into(),
            bus: BusKind::Sata,
            media: MediaKind::Unknown,
            removable: false,
            size: 1000,
            sector_size: 512,
            style: PartitionStyle::Mbr,
            usable: (0, 1000),
            partitions: vec![partition.clone()],
            health: Health::Unknown,
            image: None,
        },
        partition,
        distro: "Ubuntu".into(),
    }
}

fn linux(operation: LinuxOperation) -> Request {
    Request::Linux {
        target: Box::new(target()),
        operation,
    }
}

fn start(
    storage: &mut Storage,
    request: Request,
    wake: &Wake,
    work: impl FnOnce() -> Report + Send + 'static,
) -> Result<(), String> {
    storage.start_action_using(request, |request| {
        tasks::spawn(request.name(), wake, CancelToken::default(), work)
    })
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "Storage worker did not settle");
        thread::sleep(Duration::from_millis(1));
    }
}

fn finish(storage: &mut Storage) -> Update {
    let mut update = None;
    until(|| {
        update = storage.poll_actions();
        update.is_some()
    });
    update.unwrap()
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn held_wake(fail: bool) -> (Wake, mpsc::Receiver<()>, Release) {
    let owner = thread::current().id();
    let released = Arc::new(AtomicBool::new(false));
    let release = Release(released.clone());
    let (tx, rx) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            tx.send(()).unwrap();
            until(|| released.load(Ordering::Acquire));
            assert!(!fail, "late storage wake failed");
        }
    });
    (wake, rx, release)
}

#[test]
fn confirmed_mount_and_helper_diagnostics_survive_window_close_and_distinct_late_task_failure() {
    let mut storage = Storage::default();
    let (wake, returned, release) = held_wake(true);
    start(
        &mut storage,
        linux(LinuxOperation::Mount(true)),
        &wake,
        || {
            Report::linux(
                MountOutcome {
                    result: Ok((crate::wsl::mount_path("Ubuntu", 3, 1), false)),
                    notices: vec!["bounded output warning".into()],
                    errors: vec!["helper exited with code 7".into()],
                    uncertain: false,
                },
                |(path, writable)| Effect::Mounted(path, writable),
            )
        },
    )
    .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    storage.open = false;
    storage.block_actions();
    assert!(storage.actions_running() && storage.linux_busy(3, 1));
    assert!(storage.poll_actions().is_none() && storage.linux_mounts.is_empty());
    assert!(
        start(&mut storage, eject_request('Q'), &Wake::new(|_| {}), || {
            panic!("Closing accepted a new request")
        })
        .unwrap_err()
        .contains("Keep running")
    );
    storage.resume_actions();
    assert!(
        start(
            &mut storage,
            Request::Image("owned fake image".into()),
            &Wake::new(|_| {}),
            || { panic!("Keep running replaced the original request") }
        )
        .unwrap_err()
        .contains("current storage action")
    );
    drop(release);
    let update = finish(&mut storage);
    assert!(update.failed);
    assert!(
        update
            .notices
            .iter()
            .any(|message| message == "bounded output warning")
    );
    assert!(update.navigate.is_some() && update.rescan);
    let error = storage.action_error().unwrap();
    assert!(
        error.contains("helper exited with code 7") && error.contains("late storage wake failed")
    );
    let record = &storage.linux_mounts[0];
    assert!(!record.writable && !record.uncertain);
    assert_eq!(record.disk_serial, "fake-serial");
    assert!(storage.persistence_pending());
    assert!(storage.poll_actions().is_none() && !storage.actions_running());
}

#[test]
fn failed_spawn_leaves_the_intent_unaccepted_without_busy_state_or_possible_effects() {
    let mut storage = Storage::default();
    let error = storage
        .start_action_using(linux(LinuxOperation::Mount(false)), |request| {
            Err(TaskError::Spawn {
                name: request.name().into(),
                error: std::io::Error::other("injected startup failure"),
            })
        })
        .unwrap_err();
    assert!(error.contains("injected startup failure"));
    assert!(!storage.actions_running() && !storage.persistence_pending());
    assert!(storage.linux_mounts.is_empty() && storage.poll_actions().is_none());
    start(&mut storage, eject_request('Q'), &Wake::new(|_| {}), || {
        Report::simple(Ok(Effect::Done("injected eject receipt".into())))
    })
    .unwrap();
    assert!(!finish(&mut storage).failed);
}

#[test]
fn uncertain_mounts_persist_and_block_changes_until_an_explicit_read_only_check_settles_them() {
    let mut storage = Storage::default();
    start(
        &mut storage,
        linux(LinuxOperation::Mount(true)),
        &Wake::new(|_| {}),
        || {
            Report::linux(
                MountOutcome {
                    result: Err::<(PathBuf, bool), _>("mount effects unknown".into()),
                    notices: vec!["confirmed earlier attach".into()],
                    errors: vec![],
                    uncertain: true,
                },
                |(path, writable)| Effect::Mounted(path, writable),
            )
        },
    )
    .unwrap();
    let update = finish(&mut storage);
    assert!(update.failed && update.navigate.is_none());
    assert!(storage.linux_mounts[0].uncertain);
    let mut saved = Vec::new();
    storage
        .persist_mounts_using(|contents| {
            saved = contents.clone();
            Ok(())
        })
        .unwrap();
    assert!(
        storage
            .ensure_action_allowed(&linux(LinuxOperation::Unmount))
            .unwrap_err()
            .contains("Check mount")
    );
    let mut restarted = Storage::from_saved(saved);
    assert!(restarted.linux_mounts[0].uncertain);
    start(
        &mut restarted,
        linux(LinuxOperation::Check),
        &Wake::new(|_| {}),
        || Report::simple(Ok(Effect::Checked(Some(true)))),
    )
    .unwrap();
    let update = finish(&mut restarted);
    assert!(!update.failed && !update.rescan && update.navigate.is_none());
    assert!(restarted.linux_mounts[0].writable && !restarted.linux_mounts[0].uncertain);
    restarted.persist_mounts_using(|_| Ok(())).unwrap();
    assert!(
        restarted
            .ensure_action_allowed(&linux(LinuxOperation::Remount(false)))
            .is_ok()
    );
    let mut legacy = serde_json::to_value(&restarted.linux_mounts).unwrap();
    legacy[0].as_object_mut().unwrap().remove("uncertain");
    restarted = Storage::from_saved(serde_json::from_value(legacy).unwrap());
    assert!(
        restarted.linux_mounts[0].uncertain,
        "Restart trusted a stale read-write flag"
    );
}

#[test]
fn panic_or_failed_check_cannot_expose_an_old_read_write_flag_as_confirmed() {
    for checking in [false, true] {
        let mut storage = Storage::default();
        storage
            .linux_mounts
            .push(LinuxMount::at(&target(), true, false));
        let request = linux(if checking {
            LinuxOperation::Check
        } else {
            LinuxOperation::Remount(false)
        });
        start(&mut storage, request, &Wake::new(|_| {}), move || {
            if checking {
                Report::simple(Err("injected failed inspection".into()))
            } else {
                panic!("injected unreported mutation");
            }
        })
        .unwrap();
        let update = finish(&mut storage);
        assert!(update.failed && update.navigate.is_none());
        assert!(storage.linux_mounts[0].uncertain);
        assert!(
            storage.linux_mounts[0].writable,
            "Lost the explicitly last-known mode"
        );
        let error = storage.action_error().unwrap();
        assert!(error.contains(if checking {
            "failed inspection"
        } else {
            "effects are unconfirmed"
        }));
    }
}

#[test]
fn confirmed_unmount_waits_for_actual_exit_and_save_retry_does_not_repeat_the_action() {
    let mut storage = Storage::default();
    storage
        .linux_mounts
        .push(LinuxMount::at(&target(), false, false));
    let original = storage.saved_mounts();
    let (wake, returned, release) = held_wake(false);
    let dispatched = Arc::new(AtomicBool::new(false));
    let work = dispatched.clone();
    start(
        &mut storage,
        linux(LinuxOperation::Unmount),
        &wake,
        move || {
            assert!(
                !work.swap(true, Ordering::AcqRel),
                "Repeated the accepted mutation"
            );
            Report::simple(Ok(Effect::Unmounted("confirmed unmount".into())))
        },
    )
    .unwrap();
    returned.recv_timeout(WAIT).unwrap();
    storage.block_actions();
    assert!(storage.poll_actions().is_none() && storage.linux_mounts.len() == 1);
    drop(release);
    let update = finish(&mut storage);
    assert!(!update.failed && storage.linux_mounts.is_empty());
    assert_eq!(update.notices, ["confirmed unmount"]);
    assert!(
        storage
            .persist_mounts_using(|_| Err("injected save denied".into()))
            .is_err()
    );
    assert!(
        storage.persistence_pending()
            && storage.persistence_error().unwrap().contains("save denied")
    );
    assert!(dispatched.load(Ordering::Acquire) && !storage.actions_running());
    let mut saved = original;
    storage
        .persist_mounts_using(|contents| {
            saved = contents.clone();
            Ok(())
        })
        .unwrap();
    assert!(saved.is_empty());
    assert!(!storage.persistence_pending() && storage.persistence_error().is_none());
    assert!(storage.poll_actions().is_none());
    storage.resume_actions();
    assert!(
        storage
            .ensure_action_allowed(&linux(LinuxOperation::Mount(false)))
            .is_ok()
    );
}

struct MountFixture(PathBuf);

impl MountFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-mount-store-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> PathBuf {
        self.0.join("linux-mounts.json")
    }

    fn load(&self) -> (Configuration<Vec<LinuxMount>>, Storage) {
        let (owner, saved) =
            Configuration::load(Some(&self.0), "linux-mounts.json", 8192, Vec::new(), Ok);
        let mut storage = Storage::from_saved(saved);
        storage.observe_persistence(owner.error(), !owner.pending());
        (owner, storage)
    }
}

impl Drop for MountFixture {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            lucis_rover_ops::osfs::remove_file(&entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn preserve_mounts(owner: &mut Configuration<Vec<LinuxMount>>, storage: &mut Storage) {
    let wake = Wake::new(|_| {});
    owner.prepare_recovery(&storage.saved_mounts(), &wake);
    until(|| {
        owner.poll();
        !owner.busy()
    });
    assert!(owner.reviewing());
    owner.preserve_current(&storage.saved_mounts(), &wake);
    until(|| {
        owner.poll();
        !owner.busy()
    });
    storage.observe_persistence(owner.error(), !owner.pending());
    assert!(!owner.pending() && owner.error().is_none());
}

#[test]
fn corrupt_mount_inputs_are_retained_without_blocking_read_only_checks() {
    let mut future = serde_json::to_value(vec![LinuxMount::at(&target(), false, false)]).unwrap();
    future[0]["future_mount_options"] = serde_json::json!({"keep": true});
    for original in [b"{]".to_vec(), serde_json::to_vec(&future).unwrap()] {
        let fixture = MountFixture::new();
        fs::write(fixture.path(), &original).unwrap();
        let (mut owner, mut storage) = fixture.load();
        assert!(storage.linux_mounts.is_empty() && storage.persistence_pending());
        assert!(storage.persistence_error().is_some());
        assert!(storage.ensure_action_allowed(&eject_request('Q')).is_err());
        assert!(
            storage
                .ensure_action_allowed(&linux(LinuxOperation::Check))
                .is_ok()
        );
        assert!(
            storage
                .persist_mounts_using(|value| owner.save_confirmed(value))
                .is_err()
        );
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
        preserve_mounts(&mut owner, &mut storage);
        assert!(!storage.persistence_pending() && storage.persistence_error().is_none());
        assert!(
            owner
                .preserved()
                .iter()
                .any(|path| fs::read(path).unwrap() == original)
        );
        assert!(
            serde_json::from_slice::<Vec<LinuxMount>>(&fs::read(fixture.path()).unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(
            storage
                .ensure_action_allowed(&linux(LinuxOperation::Mount(false)))
                .is_ok()
        );
    }
}

#[test]
fn accepted_mount_receipts_survive_write_conflicts_recovery_and_restart_uncertainty() {
    let fixture = MountFixture::new();
    fs::write(fixture.path(), b"[]").unwrap();
    let (mut owner, mut storage) = fixture.load();
    start(
        &mut storage,
        linux(LinuxOperation::Mount(true)),
        &Wake::new(|_| {}),
        || {
            Report::simple(Ok(Effect::Mounted(
                r"C:\owned fake Linux mount".into(),
                true,
            )))
        },
    )
    .unwrap();
    let update = finish(&mut storage);
    assert!(!update.failed && update.navigate.is_some());
    let accepted = storage.saved_mounts();
    assert!(accepted[0].writable && !accepted[0].uncertain);
    let competing = br#"[{"future_mount_record":"retain exact bytes"}]"#;
    fs::write(fixture.path(), competing).unwrap();
    assert!(
        storage
            .persist_mounts_using(|value| owner.save_confirmed(value))
            .is_err()
    );
    assert_eq!(fs::read(fixture.path()).unwrap(), competing);
    assert_eq!(storage.saved_mounts(), accepted);
    owner.retry();
    storage.observe_persistence(owner.error(), !owner.pending());
    assert!(storage.persistence_error().is_some() && storage.persistence_pending());
    preserve_mounts(&mut owner, &mut storage);
    assert!(!storage.persistence_pending() && storage.poll_actions().is_none());
    assert!(
        owner
            .preserved()
            .iter()
            .any(|path| fs::read(path).unwrap() == competing)
    );
    assert_eq!(
        serde_json::from_slice::<Vec<LinuxMount>>(&fs::read(fixture.path()).unwrap()).unwrap(),
        accepted
    );
    let (reopened, restarted) = fixture.load();
    assert!(reopened.error().is_none() && !restarted.persistence_pending());
    assert!(restarted.linux_mounts[0].uncertain && restarted.linux_mounts[0].writable);
    assert!(
        restarted
            .ensure_action_allowed(&linux(LinuxOperation::Unmount))
            .unwrap_err()
            .contains("Check mount")
    );
    assert!(
        restarted
            .ensure_action_allowed(&linux(LinuxOperation::Check))
            .is_ok()
    );
}

#[test]
fn eject_helper_and_image_dispatch_keep_receipts_without_claiming_an_image_is_mounted() {
    for request in [
        eject_request('Q'),
        Request::Helper(HelperAction::RemoveMountPoint {
            volume_path: r"\\?\Volume{00000000-0000-0000-0000-000000000001}\".into(),
            mount_point: "owned fake".into(),
        }),
        Request::Image(r"C:\owned fake\owned fake image.iso".into()),
    ] {
        let image = matches!(&request, Request::Image(_));
        let helper = matches!(&request, Request::Helper(_));
        let work = request.clone();
        let mut storage = Storage::default();
        start(
            &mut storage,
            request,
            &Wake::new(|_| {}),
            move || match work {
                Request::Image(path) => Report::image(&path, |actual| {
                    assert_eq!(actual, Path::new(r"C:\owned fake\owned fake image.iso"));
                    Ok(())
                }),
                Request::Helper(_) => Report::helper(crate::winhelper::Completion {
                    result: Ok("confirmed receipt".into()),
                    exit_error: Some("helper exited with code 7".into()),
                }),
                _ => Report::simple(Ok(Effect::Done("confirmed receipt".into()))),
            },
        )
        .unwrap();
        let update = finish(&mut storage);
        assert_eq!(update.failed, helper);
        assert!(update.navigate.is_none());
        assert_eq!(update.rescan, !image);
        if image {
            assert_eq!(update.notices, ["Mounting owned fake image.iso…"]);
        }
        if helper {
            assert_eq!(
                update.notices,
                ["confirmed receipt", "helper exited with code 7"]
            );
        }
    }
    let failed = Report::image(Path::new(r"C:\owned fake\image.iso"), |_| {
        Err("injected dispatch failure".into())
    });
    assert!(
        matches!(failed.result, Err(error) if error == "Couldn't mount image.iso: injected dispatch failure")
    );
}

#[test]
fn a_scan_quietly_rechecks_remembered_mounts_and_reports_one_wsl_dropped() {
    let target = target();
    let mut storage = Storage {
        linux_mounts: vec![LinuxMount::at(&target, false, false)],
        snap: Some(Snapshot {
            disks: vec![target.disk.clone()],
            ..Snapshot::default()
        }),
        ..Storage::default()
    };
    storage.recheck = storage.linux_mounts.clone();
    let next = storage
        .next_recheck()
        .expect("the remembered mount is re-checked");
    assert!(storage.linux_mounts[0].matches(&next));
    assert!(
        storage.next_recheck().is_none(),
        "each record is checked once per scan"
    );

    for (mounted, lost) in [(Some(false), false), (None, true)] {
        storage.quiet_check = true;
        start(
            &mut storage,
            linux(LinuxOperation::Check),
            &Wake::new(|_| {}),
            move || Report::simple(Ok(Effect::Checked(mounted))),
        )
        .unwrap();
        let update = finish(&mut storage);
        assert!(!storage.quiet_check);
        if lost {
            assert!(storage.linux_mounts.is_empty());
            assert!(
                update
                    .notices
                    .iter()
                    .any(|n| n.contains("no longer mounted in WSL"))
            );
        } else {
            assert_eq!(storage.linux_mounts.len(), 1);
            assert!(
                update.notices.is_empty(),
                "a confirmed mount needs no notice"
            );
        }
    }
}
