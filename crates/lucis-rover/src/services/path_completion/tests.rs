use super::*;
use lucis_rover_ops::osfs;
use std::{
    cell::Cell,
    fs, io, iter,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

const TIMEOUT: Duration = Duration::from_secs(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-path-completion-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned completion fixture cleanup failed: {error}");
        }
    }
}

fn finish(model: &mut PathCompletions) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(model.poll());
        if !model.query.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "Completion worker did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn completes_child_folders() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    for name in ["alpha", "Alps", "beta"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    fs::write(root.join("alpine.txt"), b"").unwrap();
    let names = |completion: &Completion| -> Vec<String> {
        completion
            .children
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let cancel = CancelToken::default();
    let completion = scan::complete(&root.join("al"), false, &cancel).unwrap();
    assert!(completion.exact.is_none());
    assert_eq!(names(&completion), ["alpha", "Alps"]);
    let completion = scan::complete(root, true, &cancel).unwrap();
    assert_eq!(completion.exact.as_deref(), Some(root.as_path()));
    assert_eq!(names(&completion), ["alpha", "Alps", "beta"]);
    let completion = scan::complete(&root.join("beta"), false, &cancel).unwrap();
    assert!(completion.exact.is_some() && completion.children.is_empty());
}

#[test]
fn same_query_base_changes_and_returning_to_the_first_base_reject_queued_old_folders() {
    let fixture = Fixture::new();
    let left = fixture.0.join("left");
    let right = fixture.0.join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    fs::create_dir(left.join("obsolete")).unwrap();
    fs::create_dir(right.join("other")).unwrap();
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
    let mut model = PathCompletions::default();
    model.request(r".\", Some(&left), false, &wake);
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    fs::remove_dir(left.join("obsolete")).unwrap();
    fs::create_dir(left.join("current")).unwrap();
    let wake = Wake::new(|_| {});
    model.request(r".\", Some(&right), false, &wake);
    model.request(r".\", Some(&left), false, &wake);
    assert!(model.poll().is_empty() && model.snapshot().is_none());
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    let snapshot = model.snapshot().unwrap();
    assert_eq!(snapshot.exact.as_ref(), Some(&left));
    assert_eq!(snapshot.children, [left.join("current")]);
    assert!(model.diagnostic().is_none());
}

#[test]
fn closing_retains_the_live_slot_and_reports_late_failure_without_reopening_old_results() {
    let mut model = PathCompletions::default();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (token_tx, token_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("late closed completion failure");
        }
    });
    model.start(&wake, move |cancel| {
        token_tx.send(cancel.clone()).unwrap();
        Ok(Completion {
            exact: Some("closed".into()),
            ..Default::default()
        })
    });
    let cancel = token_rx.recv_timeout(TIMEOUT).unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    model.clear();
    assert!(cancel.is_cancelled() && model.query.is_busy());
    let wake = Wake::new(|_| {});
    model.start(&wake, |_| {
        Ok(Completion {
            exact: Some("new palette".into()),
            ..Default::default()
        })
    });
    assert!(model.poll().is_empty() && model.snapshot().is_none());
    release_tx.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("late closed completion failure"));
    assert_eq!(
        model.snapshot().unwrap().exact.as_deref(),
        Some(Path::new("new palette"))
    );
    assert!(model.diagnostic().is_none());
    model.clear();
    assert!(model.snapshot().is_none() && model.diagnostic().is_none());
}

#[test]
fn read_failures_need_explicit_retry_and_inactive_or_invalid_inputs_do_not_spawn() {
    let fixture = Fixture::new();
    let missing = fixture.0.join("missing");
    let input = format!("{}\\", missing.display());
    let wake = Wake::new(|_| {});
    let mut model = PathCompletions::default();
    model.request(&input, None, false, &wake);
    assert!(finish(&mut model).is_empty());
    assert!(model.snapshot().is_none());
    assert!(model.diagnostic().unwrap().contains("Couldn't list"));
    fs::create_dir(&missing).unwrap();
    fs::create_dir(missing.join("recovered")).unwrap();
    model.request(&input, None, false, &wake);
    assert!(!model.query.is_busy() && model.snapshot().is_none());
    model.retry();
    model.request(&input, None, false, &wake);
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.snapshot().unwrap().children,
        [missing.join("recovered")]
    );
    assert!(model.diagnostic().is_none());

    model.start(&wake, |_| panic!("active completion failure"));
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(
        model
            .diagnostic()
            .unwrap()
            .contains("active completion failure")
    );
    for (query, commands) in [
        (&input[..], true),
        (">C:\\", false),
        ("ordinary name", false),
    ] {
        model.request(query, None, commands, &wake);
        assert!(!model.query.is_busy());
        assert!(model.snapshot().is_none() && model.diagnostic().is_none());
    }
    model.request(r".\", None, false, &wake);
    assert!(!model.query.is_busy());
    assert!(model.diagnostic().unwrap().contains("no current folder"));
}

#[test]
fn unreadable_entries_keep_partial_results_and_cannot_escape_the_scan_budget() {
    let seen = Cell::new(0);
    let entries = iter::from_fn(|| {
        seen.set(seen.get() + 1);
        assert!(
            seen.get() <= 20_001,
            "Error entries escaped the scan budget"
        );
        Some(Err(io::Error::other("injected unreadable completion")))
    });
    let mut result = Completion::default();
    scan::collect(&mut result, entries, "", &CancelToken::default()).unwrap();
    assert!(
        result
            .warning
            .as_deref()
            .unwrap()
            .contains("injected unreadable completion")
    );

    let fixture = Fixture::new();
    let child = fixture.0.join("kept");
    fs::create_dir(&child).unwrap();
    let entries = osfs::read_dir(&fixture.0)
        .unwrap()
        .chain(iter::once(Err(io::Error::other(
            "partial completion failure",
        ))));
    let mut result = Completion::default();
    scan::collect(&mut result, entries, "", &CancelToken::default()).unwrap();
    assert_eq!(result.children, [child]);
    assert!(
        result
            .warning
            .as_deref()
            .unwrap()
            .contains("partial completion failure")
    );
}

#[cfg(windows)]
#[test]
fn native_parent_and_non_unicode_child_paths_are_not_replaced_by_display_aliases() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let fixture = Fixture::new();
    let alias = fixture.0.join("native");
    let native = fixture.0.join("native. ");
    osfs::create_dir(&alias).unwrap();
    osfs::create_dir(&alias.join("wrong")).unwrap();
    osfs::create_dir(&native).unwrap();
    let child = native.join(OsString::from_wide(&[b'x' as u16, 0xD800]));
    osfs::create_dir(&child).unwrap();
    let completion = scan::complete(&native, true, &CancelToken::default()).unwrap();
    assert_eq!(completion.exact.as_ref(), Some(&native));
    assert_eq!(completion.children, [child]);
    assert!(completion.warning.is_none());
}
