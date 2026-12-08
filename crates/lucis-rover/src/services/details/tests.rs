use super::*;
use crate::preview::PreviewContent;
use std::{
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn data(path: &str, text: &str) -> DetailsData {
    DetailsData {
        preview: PreviewData {
            path: PathBuf::from(path),
            size: Some(text.len() as u64),
            modified: None,
            content: PreviewContent::Info(text.into()),
            props: Vec::new(),
        },
        metadata: Err("Metadata is not loaded by the controlled test worker.".into()),
    }
}

fn text(model: &Details) -> Option<&str> {
    match &model
        .data()
        .and_then(|result| result.as_ref().ok())?
        .preview
        .content
    {
        PreviewContent::Info(text) | PreviewContent::Text(text) => Some(text),
        _ => panic!("Unexpected details content"),
    }
}

fn finish(model: &mut Details) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(model.poll());
        if !model.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Details worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn returning_to_the_same_path_cannot_accept_its_obsolete_queued_preview() {
    let mut model = Details::default();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    assert!(model.request_using("same".into(), &wake, |_| Ok(data("same", "obsolete"))));
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    let wake = Wake::new(|_| {});
    assert!(model.request_using("other".into(), &wake, |_| panic!("Obsolete work started")));
    assert!(model.request_using("same".into(), &wake, |_| Ok(data("same", "current"))));
    assert!(model.poll().is_empty() && model.data().is_none());
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_eq!(text(&model), Some("current"));
}

#[test]
fn hidden_panes_cancel_pending_work_without_erasing_other_panes_or_accepted_cache() {
    let mut models = [Details::default(), Details::default()];
    let wake = Wake::new(|_| {});
    models[1].request_using("right".into(), &wake, |_| Ok(data("right", "kept")));
    assert!(finish(&mut models[1]).is_empty());

    let (token_tx, token_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    models[0].request_using("left".into(), &wake, move |cancel| {
        token_tx.send(cancel.clone()).unwrap();
        release_rx.recv_timeout(TIMEOUT).unwrap();
        Ok(data("left", "obsolete"))
    });
    let cancel = token_rx.recv_timeout(TIMEOUT).unwrap();
    models[0].suspend();
    assert!(cancel.is_cancelled());
    assert_eq!(text(&models[1]), Some("kept"));
    assert!(models[0].request_using("left".into(), &wake, |_| Ok(data("left", "resumed"))));
    release_tx.send(()).unwrap();
    assert!(finish(&mut models[0]).is_empty());
    assert_eq!(text(&models[0]), Some("resumed"));

    models[0].suspend();
    assert!(!models[0].request_using("left".into(), &wake, |_| panic!("Cached work restarted")));
    assert_eq!(text(&models[0]), Some("resumed"));
    assert!(models[0].request(None, Default::default(), &wake));
    assert!(models[0].data().is_none());
    assert_eq!(text(&models[1]), Some("kept"));
}

#[test]
fn failures_remain_explicit_without_retries_or_repopulating_a_cleared_selection() {
    let mut model = Details::default();
    let wake = Wake::new(|_| {});
    model.request_using("missing".into(), &wake, |_| Err("file was removed".into()));
    assert!(finish(&mut model).is_empty());
    assert!(matches!(model.data(), Some(Err(error)) if error == "file was removed"));
    assert!(!model.request_using("missing".into(), &wake, |_| panic!("Automatic retry")));

    model.request_using("failed".into(), &wake, |_| {
        panic!("controlled details failure")
    });
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("controlled details failure"));
    assert!(matches!(model.data(), Some(Err(error)) if error.contains("details-preview")));

    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let failed_wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("retired details wake failed");
        }
    });
    model.request_using("retired".into(), &failed_wake, |_| {
        Ok(data("retired", "ignored"))
    });
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    assert!(model.clear());
    release_tx.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired details wake failed"));
    assert!(model.path.is_none() && model.data().is_none());
}

#[test]
fn actual_pane_refresh_reloads_same_path_bytes_and_metadata_without_losing_selection() {
    use lucis_rover_core::pane::{LoadState, Pane};
    use std::{fs, time::SystemTime};

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            for result in [
                fs::remove_file(self.0.join("selected.txt")),
                fs::remove_dir(&self.0),
            ] {
                if let Err(error) = result {
                    eprintln!("Owned details fixture cleanup failed: {error}");
                }
            }
        }
    }
    fn wait(pane: &mut Pane) {
        let deadline = Instant::now() + TIMEOUT;
        while matches!(pane.state(), LoadState::Loading) {
            assert!(
                Instant::now() < deadline,
                "Directory listing did not finish"
            );
            pane.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(pane.state(), LoadState::Ready { .. }));
    }
    fn listing(pane: &Pane) -> PaneListing {
        PaneListing {
            tab: 1,
            generation: pane.listing_generation(),
            path: pane.current().unwrap().to_path_buf(),
        }
    }
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lucis-details-refresh-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let path = fixture.0.join("selected.txt");
    fs::write(&path, "original").unwrap();
    let mut pane = Pane::new(|| {});
    pane.navigate(fixture.0.clone());
    wait(&mut pane);
    pane.select_all();
    let mut model = Details::default();
    let wake = Wake::new(|_| {});
    model.observe([&listing(&pane)]);
    assert!(model.request(Some(path.clone()), Default::default(), &wake));
    assert!(finish(&mut model).is_empty());
    assert_eq!(text(&model), Some("original"));

    let updated = "changed file contents and size";
    fs::write(&path, updated).unwrap();
    assert_eq!(
        model
            .data()
            .unwrap()
            .as_ref()
            .unwrap()
            .metadata
            .as_ref()
            .unwrap()
            .len(),
        "original".len() as u64,
        "Accepted metadata stays an owned snapshot until the listing refreshes"
    );
    pane.refresh();
    model.observe([&listing(&pane)]);
    assert!(model.request(Some(path.clone()), Default::default(), &wake));
    assert!(finish(&mut model).is_empty());
    wait(&mut pane);
    assert_eq!(text(&model), Some(updated));
    assert_eq!(
        model.data().unwrap().as_ref().unwrap().preview.size,
        Some(updated.len() as u64)
    );
    assert_eq!(
        model
            .data()
            .unwrap()
            .as_ref()
            .unwrap()
            .metadata
            .as_ref()
            .unwrap()
            .len(),
        updated.len() as u64
    );
    assert_eq!(pane.selected_entries().next().unwrap().path, path);
    model.observe([&listing(&pane)]);
    assert!(!model.request(Some(path), Default::default(), &wake));
}

#[test]
fn related_revision_retires_queued_output_but_unrelated_and_repeated_revisions_do_not() {
    let mut model = Details::default();
    let mut listing = PaneListing {
        tab: 1,
        generation: 1,
        path: PathBuf::from(r"C:\details\parent"),
    };
    let mut other = PaneListing {
        tab: 2,
        generation: 1,
        path: PathBuf::from(r"C:\unrelated"),
    };
    model.observe([&listing, &other]);
    let path = listing.path.join("selected");
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        }
    });
    model.request_using(path.clone(), &wake, |_| Ok(data("selected", "obsolete")));
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    let wake = Wake::new(|_| {});
    other.generation += 1;
    model.observe([&listing, &other]);
    assert!(!model.request_using(path.clone(), &wake, |_| panic!("Unrelated refresh")));
    listing.generation += 1;
    model.observe([&listing, &other]);
    assert!(model.request_using(path.clone(), &wake, |_| Ok(data("selected", "refreshed"))));
    model.observe([&listing, &other]);
    assert!(!model.request_using(path, &wake, |_| panic!("Repeated refresh")));
    assert!(model.poll().is_empty() && model.data().is_none());
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_eq!(text(&model), Some("refreshed"));
}
