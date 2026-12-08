use super::*;
use std::{fs, os::windows::io::FromRawHandle, path::PathBuf};
use windows::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle},
    System::{JobObjects::IsProcessInJob, Threading::GetCurrentProcess},
};

const PROBE_ROOT: &str = "LUCIS_ROVER_PROCESS_JOB_PROBE";
const PROBE_TEST: &str = "process::containment_tests::owned_job_probe_entry";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let id = windows::core::GUID::new().unwrap().to_u128();
        let root = std::env::temp_dir().join(format!(
            "lucis-owned-job-probe-{}-{id:032x}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn publish(&self, name: &str, value: &str) -> io::Result<()> {
        let temporary = self.0.join(format!("{name}.tmp"));
        fs::write(&temporary, value)?;
        fs::rename(temporary, self.0.join(name))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in [
            "control",
            "control.tmp",
            "result",
            "result.tmp",
            "mutation-finished",
            "mutation-child-finished",
        ] {
            if let Err(error) = fs::remove_file(self.0.join(name))
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("Couldn't clean owned process probe {name}: {error}");
            }
        }
        if let Err(error) = fs::remove_dir(&self.0) {
            eprintln!("Couldn't remove owned process probe fixture: {error}");
        }
    }
}

#[test]
fn owned_job_probe_entry() {
    let Some(root) = std::env::var_os(PROBE_ROOT) else {
        eprintln!("Internal job-membership child probe is inactive.");
        return;
    };
    let root = PathBuf::from(root);
    let control = root.join("control");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !control.exists() {
        assert!(Instant::now() < deadline, "Missing owned probe control");
        thread::sleep(Duration::from_millis(1));
    }
    let value = fs::read_to_string(control).unwrap();
    let raw: usize = value.parse().unwrap();
    // SAFETY: the parent duplicates its live private job into this child and publishes
    // that child-local handle through this exclusively owned fixture before inspection.
    let job = unsafe { OwnedHandle::from_raw_handle(raw as *mut _) };
    let mut inside = Default::default();
    // SAFETY: GetCurrentProcess is a borrowed pseudo handle; job is the owned duplicate
    // from the parent. The output remains valid for this synchronous query.
    unsafe {
        IsProcessInJob(
            GetCurrentProcess(),
            Some(HANDLE(job.as_raw_handle())),
            &mut inside,
        )
    }
    .unwrap();
    let fixture = std::mem::ManuallyDrop::new(Fixture(root));
    fixture
        .publish("result", &inside.as_bool().to_string())
        .unwrap();
    thread::sleep(Duration::from_millis(200));
}

#[test]
fn owned_mutation_probe_entry() {
    let Some(root) = std::env::var_os(PROBE_ROOT) else {
        return;
    };
    let marker = PathBuf::from(root).join("mutation-finished");
    for limit in [0, 1024] {
        let mut command = Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::Write('x' * 131072); [Console]::Error.Write('y' * 131072); \
             [IO.File]::WriteAllText($env:LUCIS_OWNED_MUTATION_MARKER, 'completed'); exit 7",
            ])
            .env("LUCIS_OWNED_MUTATION_MARKER", &marker);
        let captured = capture_mutation(&mut command, limit).unwrap();
        assert_eq!(captured.output.status.code(), Some(7));
        assert!(captured.truncated);
        assert!(captured.output.stdout.len() + captured.output.stderr.len() <= limit);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "completed");
    }
}

#[test]
fn excess_mutation_output_is_drained_without_stopping_the_owned_effect() {
    let fixture = Fixture::new();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "process::containment_tests::owned_mutation_probe_entry",
            "--nocapture",
        ])
        .env(PROBE_ROOT, &fixture.0);
    let captured = capture(&mut command, Duration::from_secs(20), None, 16 * 1024).unwrap();
    assert!(
        captured.status.success(),
        "{}\n{}",
        captured.stdout,
        captured.stderr
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("mutation-finished")).unwrap(),
        "completed"
    );
}

#[test]
fn owned_mutation_descendant_entry() {
    let Some(root) = std::env::var_os("LUCIS_OWNED_MUTATION_TREE_ROOT") else {
        return;
    };
    if std::env::var_os("LUCIS_OWNED_MUTATION_TREE_CHILD").is_some() {
        thread::sleep(Duration::from_millis(300));
        fs::write(
            PathBuf::from(root).join("mutation-child-finished"),
            "completed",
        )
        .unwrap();
        println!("delegated-output-confirmed");
        return;
    }
    // Model an installer that delegates work and exits without waiting for its child.
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process::containment_tests::owned_mutation_descendant_entry",
            "--nocapture",
        ])
        .env("LUCIS_OWNED_MUTATION_TREE_CHILD", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    drop(child);
}

#[test]
fn owned_mutation_tree_probe_entry() {
    let Some(root) = std::env::var_os("LUCIS_OWNED_MUTATION_TREE_ROOT") else {
        return;
    };
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "process::containment_tests::owned_mutation_descendant_entry",
        "--nocapture",
    ]);
    let output = capture_mutation(&mut command, 16 * 1024).unwrap();
    assert!(output.output.status.success());
    assert!(String::from_utf8_lossy(&output.output.stdout).contains("delegated-output-confirmed"));
    assert_eq!(
        fs::read_to_string(PathBuf::from(root).join("mutation-child-finished"))
            .expect("delegated mutation must finish before accepted capture returns"),
        "completed"
    );
}

#[test]
fn accepted_mutation_waits_for_its_delegated_child() {
    let fixture = Fixture::new();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "process::containment_tests::owned_mutation_tree_probe_entry",
            "--nocapture",
        ])
        .env("LUCIS_OWNED_MUTATION_TREE_ROOT", &fixture.0);
    let output = capture(&mut command, Duration::from_secs(20), None, 16 * 1024).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        output.stdout,
        output.stderr
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("mutation-child-finished")).unwrap(),
        "completed"
    );
    let root = fixture.0.clone();
    drop(fixture);
    assert!(!root.try_exists().unwrap());
}

#[test]
fn command_entry_cannot_run_before_it_belongs_to_its_private_job() {
    let fixture = Fixture::new();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", PROBE_TEST, "--nocapture"])
        .env(PROBE_ROOT, &fixture.0);
    let mut ran_before_assignment = false;
    let output = capture_bytes_using(
        &mut cmd,
        Duration::from_secs(10),
        None,
        16 * 1024,
        |child, job| {
            let mut remote = HANDLE::default();
            // SAFETY: both process handles and the private job are live. The returned
            // duplicate belongs only to this owned child and is closed by its probe.
            unsafe {
                DuplicateHandle(
                    GetCurrentProcess(),
                    job.handle(),
                    HANDLE(child.as_raw_handle()),
                    &mut remote,
                    0,
                    false,
                    DUPLICATE_SAME_ACCESS,
                )
            }
            .map_err(io::Error::other)?;
            fixture.publish("control", &(remote.0 as usize).to_string())?;
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if fixture.0.join("result").exists() {
                    ran_before_assignment = true;
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        },
    );
    let membership = fs::read_to_string(fixture.0.join("result")).unwrap();
    assert!(
        !ran_before_assignment && membership == "true",
        "Command executed before private-job assignment: before={ran_before_assignment}, membership={membership}, output={output:?}"
    );
    assert!(output.unwrap().status.success());
}
