#![cfg(windows)]
#![forbid(unsafe_code)]

use std::{fs, path::PathBuf, process::Command};

use lucis_rover_launcher::{APP_EXE, Layout};
use lucis_rover_platform::{fs::FileReference, process::capture_mutation};

struct Fixture {
    layout: Layout,
}

impl Fixture {
    fn new() -> Self {
        let suffix = lucis_rover_platform::random::bytes::<16>().unwrap();
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let root = std::env::temp_dir().join(format!("lucis-launcher-system-{suffix}"));
        fs::create_dir(&root).unwrap();
        let layout = Layout::new(root);
        fs::hard_link(
            env!("CARGO_BIN_EXE_lucis-rover-launcher"),
            layout.launcher(),
        )
        .unwrap();
        for version in ["0.1.0", "0.2.0"] {
            fs::create_dir_all(layout.version_dir(version)).unwrap();
            fs::hard_link(
                std::env::current_exe().unwrap(),
                layout.version_exe(version),
            )
            .unwrap();
        }
        Self { layout }
    }

    fn state_path(&self) -> PathBuf {
        self.layout.root.join("versions.json")
    }

    fn run(&self) -> std::process::Output {
        self.run_with_args([
            "--exact",
            "owned_app_entrypoint",
            "--ignored",
            "--nocapture",
        ])
    }

    fn run_with_args(
        &self,
        args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    ) -> std::process::Output {
        let mut command = Command::new(self.layout.launcher());
        command
            .args(args)
            .env("LUCIS_ROVER_LAUNCHER_QUIET", "1")
            .env("LUCIS_ROVER_LAUNCHER_TEST_ROOT", &self.layout.root);
        let captured = capture_mutation(&mut command, 64 * 1024).unwrap();
        assert!(!captured.truncated);
        captured.output
    }
}

#[test]
fn installer_selection_uses_the_protected_store_without_starting_an_app() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .run_with_args(["--select-installed-version", "0.2.0"])
            .status
            .success()
    );
    assert_eq!(
        fixture.layout.load().unwrap().state().current.as_deref(),
        Some("0.2.0")
    );
    fs::write(
        fixture.state_path(),
        br#"{"current":"0.1.0","bad":["0.1.0","0.2.0"]}"#,
    )
    .unwrap();
    assert!(
        fixture
            .run_with_args(["--select-installed-version", "0.2.0"])
            .status
            .success()
    );
    let state = fixture.layout.load().unwrap();
    assert_eq!(state.state().current.as_deref(), Some("0.2.0"));
    assert_eq!(state.state().bad, ["0.1.0"]);
    for version in ["0.1.0", "0.2.0"] {
        assert!(!fixture.layout.root.join(format!("ran-{version}")).exists());
    }
    let saved = fs::read(fixture.state_path()).unwrap();
    for args in [
        vec!["--select-installed-version"],
        vec!["--select-installed-version", "0.2.0", "extra"],
        vec!["--select-installed-version", "..\\elsewhere"],
        vec!["--select-installed-version", "0.3.0"],
    ] {
        let output = fixture.run_with_args(args);
        assert_eq!(output.status.code(), Some(1));
        assert!(!output.stderr.is_empty());
        assert_eq!(fs::read(fixture.state_path()).unwrap(), saved);
    }
    assert!(!fixture.layout.root.join("launcher.log").exists());
}

#[test]
fn installer_selection_preserves_corrupt_locked_and_recovery_metadata() {
    use lucis_rover_launcher::State;
    use lucis_rover_services::persistence::JsonStore;

    let fixture = Fixture::new();
    let unsupported = br#"{"current":"0.1.0","bad":[],"future_policy":"keep"}"#;
    fs::write(fixture.state_path(), unsupported).unwrap();
    let output = fixture.run_with_args(["--select-installed-version", "0.2.0"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(fs::read(fixture.state_path()).unwrap(), unsupported);
    assert!(String::from_utf8_lossy(&output.stderr).contains("not replaced or reset"));
    let original = br#"{"current":"0.1.0","bad":[]}"#;
    fs::write(fixture.state_path(), original).unwrap();
    let reader = FileReference::open_snapshot(&fixture.state_path()).unwrap();
    assert_eq!(
        fixture
            .run_with_args(["--select-installed-version", "0.2.0"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read(fixture.state_path()).unwrap(), original);
    drop(reader);
    let mut store = JsonStore::open(&fixture.state_path(), 1024 * 1024, State::default()).unwrap();
    store.edit().unwrap().current = Some("0.2.0".into());
    let recovery = store.export_recovery().unwrap();
    let saved_recovery = fs::read(&recovery).unwrap();
    assert_eq!(
        fixture
            .run_with_args(["--select-installed-version", "0.2.0"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read(fixture.state_path()).unwrap(), original);
    assert_eq!(fs::read(&recovery).unwrap(), saved_recovery);
    for version in ["0.1.0", "0.2.0"] {
        assert!(!fixture.layout.root.join(format!("ran-{version}")).exists());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.layout.root).unwrap();
    }
}

#[test]
fn confirmed_failed_version_falls_back_and_survives_launcher_restart() {
    let fixture = Fixture::new();
    fs::write(fixture.state_path(), br#"{"current":"0.2.0","bad":[]}"#).unwrap();
    assert!(fixture.run().status.success());
    for version in ["0.1.0", "0.2.0"] {
        assert!(fixture.layout.root.join(format!("ran-{version}")).is_file());
    }
    let versions = fixture.layout.load().unwrap();
    assert_eq!(versions.state().current, None);
    assert_eq!(versions.state().bad, ["0.2.0"]);
    assert!(fixture.layout.is_healthy("0.1.0"));
    let confirmed = fs::read(fixture.state_path()).unwrap();
    fs::remove_file(fixture.layout.root.join("ran-0.2.0")).unwrap();
    assert!(fixture.run().status.success());
    assert!(!fixture.layout.root.join("ran-0.2.0").exists());
    assert_eq!(fs::read(fixture.state_path()).unwrap(), confirmed);
}

#[test]
fn metadata_errors_stop_launch_or_fallback_without_resetting_the_primary() {
    let fixture = Fixture::new();
    let unsupported = br#"{"current":"0.2.0","bad":[],"future_policy":"keep"}"#;
    fs::write(fixture.state_path(), unsupported).unwrap();
    assert_eq!(fixture.run().status.code(), Some(1));
    assert_eq!(fs::read(fixture.state_path()).unwrap(), unsupported);
    for version in ["0.1.0", "0.2.0"] {
        assert!(!fixture.layout.root.join(format!("ran-{version}")).exists());
    }
    let original = br#"{"current":"0.2.0","bad":[]}"#;
    fs::write(fixture.state_path(), original).unwrap();
    let reader = FileReference::open_snapshot(&fixture.state_path()).unwrap();
    assert_eq!(fixture.run().status.code(), Some(1));
    assert_eq!(fs::read(fixture.state_path()).unwrap(), original);
    assert!(fixture.layout.root.join("ran-0.2.0").is_file());
    assert!(!fixture.layout.root.join("ran-0.1.0").exists());
    let log = fs::read_to_string(fixture.layout.root.join("launcher.log")).unwrap();
    assert!(log.contains("Couldn't confirm failed-version metadata"));
    assert!(log.contains("Automatic fallback was stopped"));
    drop(reader);
}

#[test]
#[ignore = "supervised entrypoint; only the owned launcher fixture invokes this"]
fn owned_app_entrypoint() {
    let root = PathBuf::from(
        std::env::var_os("LUCIS_ROVER_LAUNCHER_TEST_ROOT")
            .expect("an explicit owned launcher fixture is required"),
    );
    let exe = std::env::current_exe().unwrap();
    assert_eq!(exe.file_name().unwrap(), APP_EXE);
    let layout = Layout::of_app_exe(&exe).unwrap();
    assert_eq!(layout.root, root);
    assert!(
        root.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("lucis-launcher-system-")
    );
    let version = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
    assert!(matches!(version, "0.1.0" | "0.2.0"));
    fs::write(root.join(format!("ran-{version}")), b"owned test program").unwrap();
    if version == "0.1.0" {
        layout.mark_healthy(version).unwrap();
    }
}
