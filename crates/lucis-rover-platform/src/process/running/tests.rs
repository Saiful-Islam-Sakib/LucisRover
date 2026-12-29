use super::*;
use std::{
    fs,
    io::Write,
    os::windows::io::{AsHandle, FromRawHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, TerminateProcess, WaitForSingleObject},
};

const ROOT: &str = "LUCIS_ROVER_RUNNING_PROBE_ROOT";
const MODE: &str = "LUCIS_ROVER_RUNNING_PROBE_MODE";
const ENTRY: &str = "process::running::tests::owned_running_probe_entry";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lucis-running-probe-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in [
            "finish",
            "descendant-finished",
            "child-pid",
            "child-pid.tmp",
            "should-not-execute",
        ] {
            match fs::remove_file(self.0.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("Couldn't clean owned running-process fixture: {error}"),
            }
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn command(mode: &str, root: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", ENTRY, "--nocapture"])
        .env(ROOT, root)
        .env(MODE, mode);
    command
}

fn publish_child_pid(root: &Path) {
    fs::write(root.join("child-pid.tmp"), std::process::id().to_string()).unwrap();
    fs::rename(root.join("child-pid.tmp"), root.join("child-pid")).unwrap();
}

fn original_descendant(root: &Path) -> OwnedHandle {
    let pid: u32 = fs::read_to_string(root.join("child-pid"))
        .unwrap()
        .parse()
        .unwrap();
    // SAFETY: this PID was atomically published by our still-running, exclusively owned
    // descendant; retain its synchronization handle before releasing or terminating it.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
    // SAFETY: successful OpenProcess transferred this synchronization handle to us.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn wait_exit(process: &mut RunningProcess) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = process.poll().unwrap() {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "Owned running-process probe did not exit."
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn assert_exited(handle: &OwnedHandle, label: &str) {
    // SAFETY: this is a retained handle of this fixture's original process, never a reused PID.
    let result = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) };
    assert_eq!(
        result, WAIT_OBJECT_0,
        "{label}: process cleanup returned before actual exit."
    );
}

#[test]
fn owned_running_probe_entry() {
    let Some(mode) = std::env::var_os(MODE) else {
        return;
    };
    let root = PathBuf::from(std::env::var_os(ROOT).unwrap());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("lucis-running-probe-")
    );
    match mode.to_str().unwrap() {
        "logs" => {
            let mut out = io::stdout().lock();
            out.write_all(&vec![b'x'; 128 * 1024]).unwrap();
            out.write_all("owned-stdout-tail-\u{00e9}".as_bytes())
                .unwrap();
            let mut err = io::stderr().lock();
            err.write_all(&vec![b'y'; 128 * 1024]).unwrap();
            err.write_all("owned-stderr-tail-\u{1f427}".as_bytes())
                .unwrap();
            std::process::exit(7);
        }
        "delegate" | "linger" => {
            let next = if mode == "delegate" {
                "delegate-child"
            } else {
                "linger-child"
            };
            let child = command(next, &root)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            drop(child);
            if mode == "delegate" {
                std::process::exit(0);
            }
            let bytes = [b'z'; 16 * 1024];
            loop {
                io::stdout().write_all(&bytes).unwrap();
                io::stderr().write_all(&bytes).unwrap();
            }
        }
        "delegate-child" => {
            publish_child_pid(&root);
            let deadline = Instant::now() + Duration::from_secs(20);
            while !root.join("finish").exists() {
                assert!(
                    Instant::now() < deadline,
                    "Owned delegation probe was not released."
                );
                thread::sleep(Duration::from_millis(1));
            }
            fs::write(root.join("descendant-finished"), b"completed").unwrap();
            io::stdout().write_all(b"owned-delegated-tail").unwrap();
            std::process::exit(0);
        }
        "linger-child" => {
            publish_child_pid(&root);
            loop {
                thread::sleep(Duration::from_secs(1));
            }
        }
        "effect" => {
            fs::write(root.join("should-not-execute"), b"executed").unwrap();
        }
        _ => panic!("Unknown internal running-process probe"),
    }
}

#[test]
fn running_output_is_drained_with_bounded_recent_tails_and_real_nonzero_exit() {
    for limit in [0, 1024] {
        let fixture = Fixture::new();
        let mut process = RunningProcess::start(&mut command("logs", &fixture.0), limit).unwrap();
        assert_eq!(wait_exit(&mut process).code(), Some(7));
        assert!(process.output_truncated());
        assert!(process.recent_stdout().len() <= limit);
        assert!(process.recent_stderr().len() <= limit);
        if limit > 0 {
            assert!(
                process
                    .recent_stdout()
                    .ends_with("owned-stdout-tail-\u{00e9}".as_bytes())
            );
            assert!(
                process
                    .recent_stderr()
                    .ends_with("owned-stderr-tail-\u{1f427}".as_bytes())
            );
        }
        assert!(process.process.job.is_empty().unwrap());
        assert!(process.poll().unwrap().is_some());
    }
}

#[test]
fn natural_completion_waits_for_delegated_exit_and_final_output() {
    let fixture = Fixture::new();
    let mut process = RunningProcess::start(&mut command("delegate", &fixture.0), 1024).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut released = false;
    let mut descendant = None;
    loop {
        let done = process.poll().unwrap();
        if !released && process.primary_status().is_some() {
            assert!(
                done.is_none(),
                "Primary exit must not complete a still-owned descendant."
            );
            if fixture.0.join("child-pid").exists() {
                descendant = Some(original_descendant(&fixture.0));
                fs::write(fixture.0.join("finish"), b"finish").unwrap();
                released = true;
            }
        }
        if let Some(status) = done {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Owned delegated process did not finish."
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(released);
    assert_exited(
        descendant.as_ref().unwrap(),
        "natural descendant completion",
    );
    assert_eq!(
        fs::read(fixture.0.join("descendant-finished")).unwrap(),
        b"completed"
    );
    assert!(process.recent_stdout().ends_with(b"owned-delegated-tail"));
}

#[test]
fn explicit_and_emergency_cleanup_wait_for_original_parent_and_descendant_handles() {
    for emergency_drop in [false, true] {
        let fixture = Fixture::new();
        let mut process = RunningProcess::start(&mut command("linger", &fixture.0), 1024).unwrap();
        let primary = process
            .process
            .child
            .as_handle()
            .try_clone_to_owned()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !fixture.0.join("child-pid").exists() {
            assert!(process.poll().unwrap().is_none());
            assert!(
                Instant::now() < deadline,
                "Owned delegated process did not start."
            );
            thread::sleep(Duration::from_millis(1));
        }
        let child = original_descendant(&fixture.0);
        if !emergency_drop {
            assert!(!process.terminate_and_wait().unwrap().success());
            assert!(process.process.job.is_empty().unwrap());
            assert_exited(&primary, "explicit primary completion before Drop");
            assert_exited(&child, "explicit descendant completion before Drop");
        }
        drop(process);
        assert_exited(
            &primary,
            &format!("primary; emergency_drop={emergency_drop}"),
        );
        assert_exited(
            &child,
            &format!("descendant; emergency_drop={emergency_drop}"),
        );
    }
}

#[test]
fn pre_resume_error_and_panic_cleanup_never_run_or_abandon_the_suspended_command() {
    for panics in [false, true] {
        let fixture = Fixture::new();
        let mut command = command("effect", &fixture.0);
        let mut original = None;
        let result = catch_unwind(AssertUnwindSafe(|| {
            RunningProcess::start_using(&mut command, 1024, |child, _| {
                original = Some(child.as_handle().try_clone_to_owned()?);
                assert!(!panics, "injected pre-assignment panic");
                Err(io::Error::other("injected pre-assignment failure"))
            })
        }));
        match result {
            Err(_) => assert!(panics),
            Ok(result) => assert!(!panics && result.is_err()),
        }
        assert_exited(original.as_ref().unwrap(), "pre-resume cleanup");
        assert!(!fixture.0.join("should-not-execute").exists());
    }
}

#[test]
fn already_exited_unassigned_child_retains_the_original_setup_error() {
    let fixture = Fixture::new();
    let result =
        RunningProcess::start_using(&mut command("effect", &fixture.0), 1024, |child, _| {
            // SAFETY: this is this fixture's original, still-suspended child handle.
            unsafe { TerminateProcess(HANDLE(child.as_raw_handle()), 7) }
                .map_err(crate::error::io_error)?;
            // SAFETY: the retained original handle remains valid throughout the bounded wait.
            let result = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 10_000) };
            assert_eq!(result, WAIT_OBJECT_0);
            Err(io::Error::other("injected already-exited setup error"))
        });
    let Err(RunError::Io { operation, source }) = result else {
        panic!("Expected the original setup failure.");
    };
    assert_eq!(operation, "manage the background process");
    assert_eq!(source.to_string(), "injected already-exited setup error");
    assert!(!fixture.0.join("should-not-execute").exists());
}

#[test]
fn a_released_process_outlives_its_owner_and_can_be_reclaimed_and_stopped() {
    let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("PING.EXE");
    let mut command = Command::new(ping);
    command.args(["-n", "60", "127.0.0.1"]);
    let running = RunningProcess::start(&mut command, 1024).unwrap();
    let id = running.id();
    let released = running.release().unwrap();
    let created = released.creation_time().unwrap();
    drop(released);
    // The job's last handle is gone; without kill-on-close the process keeps running.
    let reclaimed = OwnedProcess::reclaim_verified(id, created).unwrap();
    assert!(reclaimed.is_running().unwrap());
    assert!(OwnedProcess::reclaim_verified(id, created + 1).is_err());
    reclaimed.terminate().unwrap();
    assert_eq!(reclaimed.wait().unwrap(), 1);
}
