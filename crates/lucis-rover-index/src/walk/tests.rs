use super::*;
use crate::{query::Query, store::Visibility};
use std::{
    io,
    os::windows::process::CommandExt,
    process::{Child, Command, Output, Stdio},
    sync::atomic::AtomicU64,
    thread,
    time::{Duration, Instant},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "lucis-index-walk-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

#[test]
fn unreadable_folders_report_partial_indexing_without_losing_readable_siblings() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("blocked")).unwrap();
    fs::write(fixture.0.join("visible.txt"), b"owned").unwrap();
    let mut index = Index::new();
    let root = index.add_root(&fixture.0.to_string_lossy());
    let issues = walk_with(
        &mut index,
        vec![(root, fixture.0.clone())],
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
        &|path| {
            if path.file_name().unwrap() == "blocked" {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "controlled folder read",
                ))
            } else {
                read_entries(path)
            }
        },
        |_| Ok(()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(issues.folders, 1);
    assert!(issues.note().unwrap().contains("controlled folder read"));
    assert!(
        index
            .lookup(&fixture.0.join("visible.txt").to_string_lossy())
            .is_some()
    );
}

#[test]
fn cancellation_waits_for_executing_readers_and_retains_late_failures() {
    use lucis_rover_core::tasks::{self, CancelToken, Wake};
    use std::sync::Mutex;

    let fixture = Fixture::new();
    for late_failure in [false, true] {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let cancel = CancelToken::default();
        let input_cancel = cancel.clone();
        let root = fixture.0.clone();
        let mut task = tasks::spawn("owned-walk-cancel", &Wake::new(|_| {}), cancel, move || {
            let mut index = Index::new();
            let id = index.add_root(&root.to_string_lossy());
            walk_with(
                &mut index,
                vec![(id, root)],
                &AtomicUsize::new(0),
                input_cancel.flag(),
                &|_| {
                    ready_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(8))
                        .unwrap();
                    assert!(!late_failure, "late owned folder-reader failure");
                    Ok(Vec::new())
                },
                |_| Ok(()),
            )
        })
        .unwrap();
        ready_rx.recv_timeout(Duration::from_secs(8)).unwrap();
        task.cancel();
        thread::sleep(Duration::from_millis(150));
        assert!(
            task.try_take().is_none(),
            "A cancelled reader still owns its live slot"
        );
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let result = loop {
            if let Some(result) = task.try_take() {
                break result.unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "Cancelled traversal did not exit"
            );
            thread::sleep(Duration::from_millis(1));
        };
        if late_failure {
            assert!(
                result
                    .unwrap_err()
                    .contains("late owned folder-reader failure")
            );
        } else {
            assert!(result.unwrap().is_none());
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("Owned index-walk fixture cleanup failed: {error}");
        }
    }
}

struct Probe(Option<Child>);

impl Probe {
    fn finish(mut self) -> (bool, Output) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let timed_out = loop {
            if self.0.as_mut().unwrap().try_wait().unwrap().is_some() {
                break false;
            }
            if Instant::now() >= deadline {
                self.0.as_mut().unwrap().kill().unwrap();
                break true;
            }
            thread::sleep(Duration::from_millis(10));
        };
        (
            timed_out,
            self.0.take().unwrap().wait_with_output().unwrap(),
        )
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            if let Err(error) = child.kill() {
                eprintln!("Owned walk-probe stop: {error}");
            }
            if let Err(error) = child.wait() {
                eprintln!("Owned walk-probe wait: {error}");
            }
        }
    }
}

#[test]
fn nested_failures_exit_and_report_instead_of_waiting_forever() {
    let fixture = Fixture::new();
    let mut failures = Vec::new();
    for mode in ["panic", "spawn"] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "walk::tests::owned_failure_probe", "--nocapture"])
            .env("LUCIS_ROVER_WALK_FAILURE_PROBE", mode)
            .env("LUCIS_ROVER_WALK_PROBE_ROOT", &fixture.0)
            .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (timed_out, output) = Probe(Some(command.spawn().unwrap())).finish();
        if timed_out || !output.status.success() {
            failures.push(format!(
                "{mode}: timeout={timed_out}, status={}; {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn owned_failure_probe() {
    let Some(mode) = std::env::var_os("LUCIS_ROVER_WALK_FAILURE_PROBE") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("LUCIS_ROVER_WALK_PROBE_ROOT").unwrap());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("lucis-index-walk-")
    );
    let mut index = Index::new();
    let id = index.add_root(&root.to_string_lossy());
    let error = walk_with(
        &mut index,
        vec![(id, root)],
        &AtomicUsize::new(0),
        &AtomicBool::new(false),
        &|path| {
            assert_ne!(mode, "panic", "controlled folder-reader panic");
            read_entries(path)
        },
        |number| {
            if mode == "spawn" && number == 1 {
                Err(io::Error::other("controlled folder-reader spawn failure"))
            } else {
                Ok(())
            }
        },
    )
    .unwrap_err();
    assert!(error.contains(if mode == "panic" {
        "controlled folder-reader panic"
    } else {
        "controlled folder-reader spawn failure"
    }));
}

#[test]
fn builds_and_refreshes_a_real_folder() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    fs::create_dir_all(root.join(r"a\b")).unwrap();
    fs::write(root.join(r"a\b\deep.txt"), "x").unwrap();
    fs::write(root.join("top.md"), "y").unwrap();
    let mut index = Index::new();
    let r = index.add_root(&root.to_string_lossy());
    assert!(
        walk_into(
            &mut index,
            vec![(r, root.clone())],
            &AtomicUsize::new(0),
            &AtomicBool::new(false)
        )
        .unwrap()
        .unwrap()
        .note()
        .is_none()
    );
    let q = Query::parse("deep").unwrap();
    let hits = index
        .search(&q, None, Visibility::default(), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(index.path(hits[0]).ends_with(r"a\b\deep.txt"));
    fs::create_dir(root.join(r"a\new")).unwrap();
    fs::write(root.join(r"a\new\fresh.txt"), "z").unwrap();
    refresh_dir(&mut index, &root.join("a")).unwrap().unwrap();
    let q = Query::parse("fresh").unwrap();
    let n = index
        .search(&q, None, Visibility::default(), &AtomicBool::new(false))
        .unwrap()
        .len();
    assert_eq!(n, 1);
}
