use super::*;
use crate::preview::PreviewContent;
use std::{
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn data(path: &str, text: &str) -> PreviewData {
    PreviewData {
        path: PathBuf::from(path),
        size: Some(text.len() as u64),
        modified: None,
        content: PreviewContent::Info(text.into()),
        props: Vec::new(),
    }
}

fn text(model: &Details) -> Option<&str> {
    match &model
        .data()
        .and_then(|result| result.as_ref().ok())?
        .content
    {
        PreviewContent::Info(text) => Some(text),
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
    assert!(models[0].request(None, &wake));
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
