use super::*;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
};

mod refresh;

const TIMEOUT: Duration = Duration::from_secs(5);

fn repo(branch: &str) -> Repo {
    Repo {
        branch: branch.into(),
        ..Default::default()
    }
}

fn finish(model: &mut Git) -> Vec<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut notices = Vec::new();
    loop {
        notices.extend(model.begin_frame());
        if model.repos.values().all(|slot| !slot.query.is_busy())
            && model.roots.values().all(|slot| !slot.is_busy())
        {
            return notices;
        }
        assert!(Instant::now() < deadline, "Git workers did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn parses_porcelain() {
    let out = "## main...origin/main [ahead 2, behind 1]\0 M src/app.rs\0A  new.rs\0\
               R  docs/b.md\0docs/a.md\0?? tmp/\0!! target/\0UU lib/x.rs\0 D old.txt\0";
    let r = parse(out);
    assert_eq!((r.branch.as_str(), r.ahead, r.behind), ("main", 2, 1));
    assert_eq!(r.changes, 6);
    assert_eq!(r.status("src/App.rs"), Some(GitStatus::Modified));
    assert_eq!(r.status("src"), Some(GitStatus::Modified));
    assert_eq!(r.status("new.rs"), Some(GitStatus::Added));
    assert_eq!(r.status("docs/b.md"), Some(GitStatus::Renamed));
    assert_eq!(r.status("docs/a.md"), None);
    assert_eq!(r.status("tmp/deep/f.txt"), Some(GitStatus::Untracked));
    assert_eq!(r.status("target/debug/x.exe"), Some(GitStatus::Ignored));
    assert_eq!(r.status("lib"), Some(GitStatus::Conflict));
    assert_eq!(r.status("old.txt"), Some(GitStatus::Deleted));
    assert_eq!(r.status("Cargo.toml"), None);
}

#[test]
fn parses_branch_variants() {
    assert_eq!(parse("## No commits yet on main\0").branch, "main");
    assert_eq!(parse("## HEAD (no branch)\0").branch, "detached HEAD");
    assert_eq!(parse("## dev\0").branch, "dev");
}

#[test]
fn cancelled_status_does_not_run_git_or_report_a_missing_executable() {
    let cancel = CancelToken::default();
    cancel.cancel();
    let error = run_status(Path::new("."), &cancel).unwrap_err();
    assert!(error.contains("Cancelled") && !error.starts_with("git: "));
}

#[test]
fn visible_repositories_are_independent_and_recent_results_are_not_restarted() {
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    for (root, branch) in [("left", "main"), ("right", "topic")] {
        model
            .request_using(root.into(), &wake, move |_| Ok(repo(branch)))
            .unwrap();
    }
    assert!(finish(&mut model).is_empty());
    assert_eq!(
        model.repos[Path::new("left")].repo.as_ref().unwrap().branch,
        "main"
    );
    assert_eq!(
        model.repos[Path::new("right")]
            .repo
            .as_ref()
            .unwrap()
            .branch,
        "topic"
    );
    model
        .request_using("left".into(), &wake, |_| panic!("recent status restarted"))
        .unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(!model.repos[Path::new("left")].query.is_busy());
}

#[test]
fn cancelled_repositories_keep_the_actual_live_budget_until_exit() {
    let mut model = Git::default();
    let (ready_tx, ready_rx) = mpsc::channel();
    let mut releases = Vec::new();
    let mut tokens = Vec::new();
    for root in ["left", "right"] {
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let ready_tx = ready_tx.clone();
        let owner = thread::current().id();
        let wake = Wake::new(move |_| {
            if thread::current().id() != owner {
                ready_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            }
        });
        let (token_tx, token_rx) = mpsc::channel();
        model
            .request_using(root.into(), &wake, move |cancel| {
                token_tx.send(cancel.clone()).unwrap();
                Ok(repo("obsolete"))
            })
            .unwrap();
        tokens.push(token_rx.recv_timeout(TIMEOUT).unwrap());
        releases.push(release_tx);
    }
    for _ in 0..2 {
        ready_rx.recv_timeout(TIMEOUT).unwrap();
    }
    assert!(model.begin_frame().is_empty());
    model.end_frame();
    assert!(tokens.iter().all(CancelToken::is_cancelled));
    let wake = Wake::new(|_| {});
    model
        .request_using("current".into(), &wake, |_| panic!("escaped live budget"))
        .unwrap();
    assert!(!model.repos.contains_key(Path::new("current")));
    releases.remove(0).send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while model.repos[Path::new("left")].query.is_busy() {
        assert!(model.begin_frame().is_empty());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    model
        .request_using("current".into(), &wake, |_| Ok(repo("current")))
        .unwrap();
    releases.remove(0).send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(model.repos[Path::new("left")].repo.is_none());
    assert!(model.repos[Path::new("right")].repo.is_none());
    assert_eq!(
        model.repos[Path::new("current")]
            .repo
            .as_ref()
            .unwrap()
            .branch,
        "current"
    );
}

#[test]
fn failed_and_retired_requests_report_errors_without_disabling_other_repositories() {
    let mut model = Git::default();
    let wake = Wake::new(|_| {});
    model
        .request_using("failed".into(), &wake, |_| panic!("active Git failure"))
        .unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("active Git failure") && notices[0].contains("failed"));
    assert!(model.repos[Path::new("failed")].repo.is_none() && !model.missing);

    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let owner = thread::current().id();
    let wake = Wake::new(move |_| {
        if thread::current().id() != owner {
            ready_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            panic!("retired Git failure");
        }
    });
    model
        .request_using("closed".into(), &wake, |_| Ok(repo("must not apply")))
        .unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    model.begin_frame();
    model.end_frame();
    release_tx.send(()).unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("retired Git failure") && notices[0].contains("closed"));
    assert!(model.repos[Path::new("closed")].repo.is_none());
    let wake = Wake::new(|_| {});
    model
        .request_using("healthy".into(), &wake, |_| Ok(repo("healthy")))
        .unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(model.repos[Path::new("healthy")].repo.is_some());
}

#[test]
fn missing_git_is_reported_once_and_does_not_spawn_per_frame_retries() {
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    model
        .request_using("repository".into(), &wake, |_| {
            Err("git: injected missing executable".into())
        })
        .unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("injected missing executable") && model.missing);
    let attempted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let check = attempted.clone();
    model
        .request_using("another".into(), &wake, move |_| {
            check.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(repo("unexpected"))
        })
        .unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(!attempted.load(std::sync::atomic::Ordering::Relaxed));
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-git-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!("Owned Git fixture cleanup failed: {error}");
        }
    }
}

#[test]
fn repository_discovery_reads_owned_ancestors_off_thread_and_caches_absent_roots() {
    let fixture = Fixture::new();
    let nested = fixture.0.join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(fixture.0.join(".git"), b"owned worktree marker").unwrap();
    let wake = Wake::new(|_| {});
    let mut model = Git::default();
    model.request(&nested, &wake).unwrap();
    assert!(model.roots[&nested].root().is_none());
    assert!(model.repos.is_empty());
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.roots[&nested].root(), Some(fixture.0.as_path()));

    let folder = fixture.0.join("not-a-repository");
    let owner = thread::current().id();
    model
        .lookup_using(&folder, &wake, move |_| {
            assert_ne!(thread::current().id(), owner);
            Ok(None)
        })
        .unwrap();
    assert!(finish(&mut model).is_empty());
    model
        .lookup_using(&folder, &wake, |_| panic!("cached absence was reprobed"))
        .unwrap();
    assert!(finish(&mut model).is_empty());
    for page in [r"\\server\share", lucis_rover_core::path::THIS_PC] {
        let folder = Path::new(page);
        model.lookup(folder, &wake).unwrap();
        assert!(!model.roots.contains_key(folder));
    }
}

#[test]
fn discovery_errors_are_retained_without_retry_loops_and_refresh_can_retry() {
    let wake = Wake::new(|_| {});
    let folder = Path::new("owned lookup");
    let mut model = Git::default();
    model
        .lookup_using(folder, &wake, |_| {
            Err("injected marker inspection failure".into())
        })
        .unwrap();
    let notices = finish(&mut model);
    assert_eq!(notices.len(), 1);
    assert!(
        model
            .error(folder)
            .unwrap()
            .contains("injected marker inspection failure")
    );
    model
        .lookup_using(folder, &wake, |_| panic!("failed lookup retried per frame"))
        .unwrap();
    assert!(finish(&mut model).is_empty());
    model.refresh(folder);
    model
        .lookup_using(folder, &wake, |_| Ok(Some("recovered repository".into())))
        .unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(model.error(folder).is_none());
    assert_eq!(
        model.roots[folder].root(),
        Some(Path::new("recovered repository"))
    );
}

#[test]
fn refreshed_discovery_retains_live_capacity_and_rejects_a_queued_old_marker() {
    let fixture = Fixture::new();
    let inner = fixture.0.join("inner");
    std::fs::create_dir(&inner).unwrap();
    std::fs::write(fixture.0.join(".git"), b"outer marker").unwrap();
    std::fs::write(inner.join(".git"), b"inner marker").unwrap();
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
    let mut model = Git::default();
    model.lookup(&inner, &wake).unwrap();
    ready_rx.recv_timeout(TIMEOUT).unwrap();
    std::fs::remove_file(inner.join(".git")).unwrap();
    model.refresh(&inner);
    let wake = Wake::new(|_| {});
    model.lookup(&inner, &wake).unwrap();
    model
        .request_using("other".into(), &wake, |_| Ok(repo("other")))
        .unwrap();
    model
        .lookup_using(Path::new("deferred"), &wake, |_| {
            panic!("escaped shared budget")
        })
        .unwrap();
    assert!(!model.roots.contains_key(Path::new("deferred")));
    assert!(model.begin_frame().is_empty());
    assert!(model.roots[&inner].is_busy() && model.roots[&inner].root().is_none());
    release_tx.send(()).unwrap();
    assert!(finish(&mut model).is_empty());
    assert!(model.roots[&inner].root().is_none());
    model.lookup(&inner, &wake).unwrap();
    assert!(finish(&mut model).is_empty());
    assert_eq!(model.roots[&inner].root(), Some(fixture.0.as_path()));
}
