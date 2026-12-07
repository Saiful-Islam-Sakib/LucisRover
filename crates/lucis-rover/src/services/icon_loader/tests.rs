use super::*;
use lucis_rover_platform::shell_images::Alpha;
use std::{
    io,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "shell image work did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn image(red: u8) -> Image {
    Image::new([1, 1], vec![red, 80, 20, 255], Alpha::Unmultiplied).unwrap()
}

fn key(name: &str) -> Key {
    Key::Thumb(PathBuf::from(r"C:\lucis-icon-fixture").join(name), 96)
}

fn green(_: &Key, cancel: CancelToken, wake: &Wake) -> Result<Task<ImageResult>, TaskError> {
    tasks::spawn("shell-image-test", wake, cancel, || Ok(Some(image(160))))
}

fn no_start(_: &Key, _: CancelToken, _: &Wake) -> Result<Task<ImageResult>, TaskError> {
    panic!("no task slot should be available");
}

fn blocked(
    loader: &mut Loader,
    key: &Key,
    wake: &Wake,
) -> (mpsc::Sender<ImageResult>, CancelToken) {
    let (tx, rx) = mpsc::channel();
    let mut rx = Some(rx);
    let mut control = None;
    let update = loader.update_using([key.clone()], wake, |_, cancel, wake| {
        control = Some(cancel.clone());
        let rx = rx.take().unwrap();
        tasks::spawn("shell-image-test", wake, cancel, move || {
            rx.recv_timeout(WAIT).map_err(|error| error.to_string())?
        })
    });
    assert!(update.errors.is_empty());
    assert!(update.images.is_empty());
    (tx, control.expect("the request must have started"))
}

fn drain(loader: &mut Loader, wake: &Wake) -> Update {
    let mut result = Update::default();
    until(|| {
        let update = loader.update_using([], wake, green);
        result.images.extend(update.images);
        result.errors.extend(update.errors);
        loader.workers.is_empty() && loader.queued.is_empty()
    });
    result
}

fn invalidate(loader: &mut Loader, path: &Path) {
    let mut changes = Changes::default();
    changes.include(path);
    loader.invalidate_related(&changes);
}

#[test]
fn invalidation_rejects_late_same_path_results_without_exceeding_two_native_calls() {
    let wake = Wake::new(|_| {});
    let mut loader = Loader::default();
    let first = key("selected.png");
    let second = key("other.png");
    let (first_tx, first_cancel) = blocked(&mut loader, &first, &wake);
    let (second_tx, second_cancel) = blocked(&mut loader, &second, &wake);
    let old = loader.slots[&first].ticket.clone();

    invalidate(&mut loader, Path::new(r"\\?\C:\lucis-icon-fixture"));
    assert!(first_cancel.is_cancelled() && second_cancel.is_cancelled());
    let update = loader.update_using([first.clone()], &wake, no_start);
    assert!(update.images.is_empty());
    assert_eq!(loader.workers.len(), WORKERS);
    assert_eq!(loader.queued.len(), 1);
    assert!(!loader.is_current(&first, &old));

    first_tx.send(Ok(Some(image(20)))).unwrap();
    let mut accepted = Vec::new();
    until(|| {
        let update = loader.update_using([], &wake, green);
        assert!(update.errors.is_empty());
        accepted.extend(update.images);
        loader.queued.is_empty()
    });
    second_tx.send(Ok(Some(image(20)))).unwrap();
    let update = drain(&mut loader, &wake);
    assert!(update.errors.is_empty());
    let current = &loader.slots[&first].ticket;
    assert!(!Arc::ptr_eq(&old.0, &current.0));
    assert!(loader.slots[&first].complete);
    accepted.extend(update.images);
    assert_eq!(accepted.len(), 1);
    for loaded in accepted {
        assert_eq!(loaded.key, first);
        assert_eq!(loaded.image.into_parts().1, [160, 80, 20, 255]);
    }
    assert!(!loader.contains(&second));
}

#[test]
fn eviction_cancels_pending_generations_for_both_entry_and_pixel_budgets() {
    for budget in ["entries", "bytes"] {
        let wake = Wake::new(|_| {});
        let mut loader = Loader::default();
        let count = if budget == "entries" { MAX_CACHED } else { 2 };
        for index in 0..count {
            loader.slots.insert(
                Key::Ext(format!("seed-{index}")),
                Slot {
                    ticket: Ticket::new(),
                    complete: true,
                    bytes: if budget == "bytes" { MAX_BYTES / 2 } else { 0 },
                },
            );
        }
        loader.recount();
        let first = key("in-flight.png");
        let trigger = key("eviction.png");
        let (old_tx, old_cancel) = blocked(&mut loader, &first, &wake);
        let old_ticket = loader.slots[&first].ticket.clone();
        let (trigger_tx, _) = blocked(&mut loader, &trigger, &wake);
        trigger_tx.send(Ok(Some(image(160)))).unwrap();
        let mut accepted = Vec::new();
        until(|| {
            let update = loader.update_using([], &wake, green);
            assert!(update.errors.is_empty());
            accepted.extend(update.images);
            !accepted.is_empty()
        });
        assert!(old_cancel.is_cancelled());
        assert!(!loader.contains(&first));
        assert_eq!(loader.slots.len(), 1);

        loader.update_using([first.clone()], &wake, green);
        old_tx.send(Ok(Some(image(20)))).unwrap();
        let update = drain(&mut loader, &wake);
        assert!(update.errors.is_empty());
        accepted.extend(update.images);
        assert_eq!(accepted.len(), 2);
        assert!(!loader.is_current(&first, &old_ticket));
        assert_eq!(loader.completed, 2);
        assert_eq!(loader.bytes, 8);
        assert!(accepted.into_iter().all(|loaded| {
            loader.is_current(&loaded.key, &loaded.ticket)
                && loaded.image.into_parts().1 == [160, 80, 20, 255]
        }));
    }
}

#[test]
fn queue_pressure_keeps_the_newest_requests_and_never_starts_a_third_call() {
    let wake = Wake::new(|_| {});
    let mut loader = Loader::default();
    let first = Key::File(PathBuf::from(r"C:\old-icons\first.exe"));
    let second = Key::File(PathBuf::from(r"C:\old-icons\second.exe"));
    let (first_tx, _) = blocked(&mut loader, &first, &wake);
    let (second_tx, _) = blocked(&mut loader, &second, &wake);
    let wanted: Vec<_> = (0..MAX_QUEUE + 5)
        .map(|index| key(&format!("{index}.png")))
        .collect();
    loader.update_using(wanted.clone(), &wake, no_start);
    assert_eq!(loader.queued.len(), MAX_QUEUE);
    assert!(!loader.contains(&wanted[0]));
    assert!(loader.contains(wanted.last().unwrap()));
    assert_eq!(loader.workers.len(), WORKERS);

    invalidate(&mut loader, Path::new(r"C:\old-icons"));
    first_tx.send(Ok(None)).unwrap();
    let mut started = Vec::new();
    until(|| {
        loader.update_using([], &wake, |key, cancel, wake| {
            started.push(key.clone());
            green(key, cancel, wake)
        });
        !started.is_empty()
    });
    assert_eq!(started.first(), wanted.last());
    assert_eq!(loader.workers.len(), WORKERS);
    loader.clear();
    second_tx.send(Ok(None)).unwrap();
    let update = drain(&mut loader, &wake);
    assert!(update.images.is_empty());
    assert!(update.errors.is_empty());
}

#[test]
fn queued_pixels_do_not_release_capacity_until_the_native_thread_really_exits() {
    let (arrived_tx, arrived_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let blocked_wake = Wake::new(move |delay| {
        if delay.is_zero() {
            arrived_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(WAIT).unwrap();
        }
    });
    let wake = Wake::new(|_| {});
    let mut loader = Loader::default();
    loader.update_using([key("first"), key("second")], &blocked_wake, green);
    for _ in 0..WORKERS {
        arrived_rx.recv_timeout(WAIT).unwrap();
    }
    let update = loader.update_using([key("third")], &wake, no_start);
    assert!(update.images.is_empty());
    assert_eq!(loader.workers.len(), WORKERS);
    assert_eq!(loader.queued.len(), 1);
    for _ in 0..WORKERS {
        release_tx.send(()).unwrap();
    }
    let update = drain(&mut loader, &wake);
    assert!(update.errors.is_empty());
    assert_eq!(update.images.len(), 3);
    assert!(loader.workers.is_empty());
    let update = loader.update_using([], &wake, no_start);
    assert!(update.images.is_empty() && update.errors.is_empty());
}

#[test]
fn spawn_failure_is_visible_paused_and_retryable_without_abandoning_active_calls() {
    for clear in [false, true] {
        let wake = Wake::new(|_| {});
        let mut loader = Loader::default();
        let (tx, cancel) = blocked(&mut loader, &key("old"), &wake);
        let update = loader.update_using([key("new")], &wake, |_, _, _| {
            Err(TaskError::Spawn {
                name: "shell-image".into(),
                error: io::Error::other("injected spawn failure"),
            })
        });
        assert_eq!(update.errors.len(), 1);
        assert!(update.errors[0].contains("Refresh to retry"));
        assert!(cancel.is_cancelled());
        assert_eq!(loader.workers.len(), 1);
        assert!(loader.slots.is_empty());
        let update = loader.update_using([key("new")], &wake, no_start);
        assert!(update.errors.is_empty());
        tx.send(Ok(None)).unwrap();
        assert!(drain(&mut loader, &wake).images.is_empty());
        if clear {
            loader.clear();
        } else {
            invalidate(&mut loader, Path::new(r"C:\lucis-icon-fixture"));
        }
        loader.update_using([key("new")], &wake, green);
        let update = drain(&mut loader, &wake);
        assert_eq!(update.images.len(), 1);
        assert!(update.errors.is_empty());
    }
}

#[test]
fn unavailable_thumbnails_and_failures_are_cached_without_retry_loops() {
    for failure in [
        "no thumbnail",
        "COM initialization",
        "work panic",
        "late wake panic",
    ] {
        let wake = Wake::new(|_| {});
        let failed_wake = Wake::new(move |delay| {
            if delay.is_zero() && failure == "late wake panic" {
                panic!("injected late wake panic");
            }
        });
        let mut loader = Loader::default();
        let request = key(failure);
        loader.update_using([request.clone()], &failed_wake, |_, cancel, wake| {
            tasks::spawn("shell-image-test", wake, cancel, move || match failure {
                "COM initialization" => Err("injected COM initialization failure".into()),
                "work panic" => panic!("injected work panic"),
                "no thumbnail" => Ok(None),
                _ => Ok(Some(image(160))),
            })
        });
        let update = drain(&mut loader, &wake);
        assert!(update.images.is_empty());
        if failure == "no thumbnail" {
            assert!(update.errors.is_empty());
        } else {
            assert_eq!(update.errors.len(), 1);
            assert!(update.errors[0].contains(failure));
        }
        assert_eq!(loader.completed, 1);
        let update = loader.update_using([request], &wake, no_start);
        assert!(update.errors.is_empty());
        assert!(loader.workers.is_empty());
    }
}

#[test]
fn a_retired_native_like_call_reports_its_late_task_failure_without_repopulating_the_cache() {
    let failed_wake = Wake::new(|delay| {
        if delay.is_zero() {
            panic!("injected retired wake failure");
        }
    });
    let mut loader = Loader::default();
    let (tx, cancel) = blocked(&mut loader, &key("old"), &failed_wake);
    loader.clear();
    assert!(cancel.is_cancelled());
    tx.send(Ok(Some(image(20)))).unwrap();
    let update = drain(&mut loader, &Wake::new(|_| {}));
    assert!(update.images.is_empty());
    assert_eq!(update.errors.len(), 1);
    assert!(update.errors[0].contains("injected retired wake failure"));
    assert!(loader.slots.is_empty());
}

#[test]
fn listing_revisions_union_both_panes_and_keep_unrelated_and_shared_icons() {
    let wake = Wake::new(|_| {});
    let mut loader = Loader::default();
    let pane = |tab, generation, path: &str| PaneListing {
        tab,
        generation,
        path: PathBuf::from(path),
    };
    let panes = [pane(1, 1, r"C:\left-icons"), pane(2, 1, r"C:\right-icons")];
    loader.observe(&panes);
    let left = Key::Thumb(PathBuf::from(r"C:\left-icons\one.png"), 96);
    let right = Key::File(PathBuf::from(r"C:\right-icons\two.exe"));
    let shared = Key::Ext("txt".into());
    loader.update_using([left.clone(), right.clone(), shared.clone()], &wake, green);
    assert!(drain(&mut loader, &wake).errors.is_empty());
    let old = loader.slots[&left].ticket.clone();
    loader.observe(&panes);
    assert!(loader.is_current(&left, &old));
    loader.observe([
        &pane(1, 2, r"C:\left-icons"),
        &pane(2, 1, r"C:\right-icons"),
    ]);
    assert!(!loader.contains(&left));
    assert!(loader.contains(&right));
    assert!(loader.contains(&shared));
    loader.update_using([left.clone()], &wake, green);
    assert_eq!(drain(&mut loader, &wake).images.len(), 1);
    assert!(!loader.is_current(&left, &old));
}

#[test]
fn dropping_the_cache_cancels_active_requests_without_an_idle_worker_pool() {
    let wake = Wake::new(|_| {});
    let mut loader = Loader::default();
    let (tx, cancel) = blocked(&mut loader, &key("active"), &wake);
    drop(loader);
    assert!(cancel.is_cancelled());
    tx.send(Ok(None)).unwrap();
    let mut idle = Loader::default();
    for _ in 0..3 {
        let update = idle.update_using([], &wake, no_start);
        assert!(update.images.is_empty() && update.errors.is_empty());
        assert!(idle.workers.is_empty() && idle.queued.is_empty());
    }
}
