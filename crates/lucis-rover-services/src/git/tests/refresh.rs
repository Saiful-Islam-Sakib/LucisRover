use super::*;
use std::fs;

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.0.join(".git"), b"owned marker").unwrap();
    fs::write(fixture.0.join("status.input"), "## main\0?? initial.txt\0").unwrap();
    fixture
}

fn request_file(model: &mut Git, root: &Path, wake: &Wake) {
    let input = root.join("status.input");
    model
        .request_using(root.to_path_buf(), wake, move |_| {
            fs::read_to_string(input)
                .map(|text| parse(&text))
                .map_err(|error| error.to_string())
        })
        .unwrap();
}

fn resolve(model: &mut Git, folder: &Path, wake: &Wake) {
    model.lookup(folder, wake).unwrap();
    assert!(finish(model).is_empty());
}

#[test]
fn explicit_refresh_reloads_recent_accepted_status_instead_of_waiting_for_backoff() {
    let fixture = fixture();
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    resolve(&mut model, &fixture.0, &wake);
    request_file(&mut model, &fixture.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&fixture.0).unwrap().repo.changes, 1);
    fs::write(
        fixture.0.join("status.input"),
        "## main\0 M tracked.txt\0?? new.txt\0",
    )
    .unwrap();
    model.refresh(&fixture.0);
    resolve(&mut model, &fixture.0, &wake);
    request_file(&mut model, &fixture.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&fixture.0).unwrap().repo.changes, 2);
}

#[test]
fn explicit_refresh_rejects_a_queued_obsolete_status_and_keeps_its_live_slot() {
    let fixture = fixture();
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    resolve(&mut model, &fixture.0, &wake);
    request_file(&mut model, &fixture.0, &wake);
    assert!(finish(&mut model).is_empty());
    fs::write(
        fixture.0.join("status.input"),
        "## obsolete\0?? obsolete.txt\0",
    )
    .unwrap();
    model.repos.get_mut(&fixture.0).unwrap().at = None;
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let blocked = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    request_file(&mut model, &fixture.0, &blocked);
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    model.refresh(&fixture.0);
    assert!(model.repos[&fixture.0].query.is_busy());
    fs::write(
        fixture.0.join("status.input"),
        "## current\0?? current.txt\0",
    )
    .unwrap();
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_ne!(
        model.repos[&fixture.0].repo.as_ref().unwrap().branch,
        "obsolete"
    );
    resolve(&mut model, &fixture.0, &wake);
    request_file(&mut model, &fixture.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&fixture.0).unwrap().repo.branch, "current");
}

#[test]
fn explicit_refresh_retries_a_previously_missing_git_executable() {
    let fixture = fixture();
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    resolve(&mut model, &fixture.0, &wake);
    model
        .request_using(fixture.0.clone(), &wake, |_| {
            Err("git: temporarily unavailable".into())
        })
        .unwrap();
    assert_eq!(finish(&mut model).len(), 1);
    assert!(model.missing && model.error(&fixture.0).is_some());
    model.refresh(&fixture.0);
    resolve(&mut model, &fixture.0, &wake);
    request_file(&mut model, &fixture.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&fixture.0).unwrap().repo.branch, "main");
    assert!(!model.missing && model.error(&fixture.0).is_none());
}

#[test]
fn actual_pane_revisions_refresh_related_status_without_losing_selection_or_other_caches() {
    use lucis_rover_core::pane::{LoadState, Pane};

    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + TIMEOUT;
        while matches!(pane.state(), LoadState::Loading) {
            pane.poll();
            assert!(
                Instant::now() < deadline,
                "Owned pane listing did not finish"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(pane.state(), LoadState::Ready { .. }));
    }

    let left = fixture();
    let other = fixture();
    let wake = Wake::new(|_| {});
    let mut pane = Pane::new(|| {});
    pane.navigate(left.0.clone());
    wait(&mut pane);
    pane.select_all();
    let selected: Vec<_> = pane
        .selected_entries()
        .map(|entry| entry.path.clone())
        .collect();
    let mut listing = PaneListing {
        tab: 1,
        generation: pane.listing_generation(),
        path: left.0.clone(),
    };
    let unrelated = PaneListing {
        tab: 2,
        generation: 1,
        path: other.0.clone(),
    };
    let mut model = Git::default();
    model.observe([&listing, &unrelated]);
    for root in [&left.0, &other.0] {
        resolve(&mut model, root, &wake);
        request_file(&mut model, root, &wake);
        assert!(finish(&mut model).is_empty());
    }
    let other_at = model.repos[&other.0].at;
    fs::write(
        left.0.join("status.input"),
        "## main\0?? one.txt\0?? two.txt\0",
    )
    .unwrap();
    pane.refresh();
    wait(&mut pane);
    listing.generation = pane.listing_generation();
    model.observe([&listing, &unrelated]);
    assert_eq!(model.view(&other.0).unwrap().repo.changes, 1);
    assert_eq!(model.repos[&other.0].at, other_at);
    resolve(&mut model, &left.0, &wake);
    request_file(&mut model, &left.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&left.0).unwrap().repo.changes, 2);
    assert_eq!(
        pane.selected_entries()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>(),
        selected
    );
    model.observe([&listing, &unrelated]);
    model
        .request_using(left.0.clone(), &wake, |_| {
            panic!("repeated revision restarted status")
        })
        .unwrap();
    assert!(finish(&mut model).is_empty());
    model.refresh(&left.0);
    assert_eq!(model.view(&other.0).unwrap().repo.changes, 1);
    assert_eq!(model.repos[&other.0].at, other_at);
}

#[test]
fn an_older_unrelated_start_failure_cannot_disable_an_explicit_executable_retry() {
    let left = fixture();
    let other = fixture();
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    resolve(&mut model, &left.0, &wake);
    resolve(&mut model, &other.0, &wake);
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let blocked = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    model
        .request_using(other.0.clone(), &blocked, |_| {
            Err("git: older executable lookup".into())
        })
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    model
        .request_using(left.0.clone(), &wake, |_| {
            Err("git: currently missing".into())
        })
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !model.missing {
        model.begin_frame();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    model.refresh(&left.0);
    release_tx.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("older executable lookup") && !model.missing);
    resolve(&mut model, &left.0, &wake);
    request_file(&mut model, &left.0, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.view(&left.0).unwrap().repo.changes, 1);
}
