use super::*;
use std::{fs, path::PathBuf};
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
        for name in ["control", "control.tmp", "result", "result.tmp"] {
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
