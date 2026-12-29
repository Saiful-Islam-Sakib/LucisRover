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
        // Hard links can't cross volumes, so the fixture lives beside the built executables
        // rather than in %TEMP%, which CI runners keep on a different drive.
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("lucis-launcher-system-{suffix}"));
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
            fs::write(
                layout
                    .version_dir(version)
                    .join(lucis_rover_services::updates::LIFECYCLE_FILE),
                lucis_rover_services::updates::LIFECYCLE_DOCUMENT,
            )
            .unwrap();
        }
        Self { layout }
    }

    /// Everything the launcher logged, from its daily files.
    fn log(&self) -> String {
        fs::read_dir(self.layout.root.join("logs"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| fs::read_to_string(entry.path()).unwrap_or_default())
            .collect()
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
            .env("LUCIS_ROVER_LAUNCHER_TEST_ROOT", &self.layout.root)
            .env("LUCIS_ROVER_CONFIG_DIR", &self.layout.root);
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
    assert!(fixture.log().is_empty());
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
    assert!(fixture.layout.is_healthy("0.1.0").unwrap());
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
    let log = fixture.log();
    assert!(log.contains("Couldn't confirm failed-version metadata"));
    assert!(log.contains("Automatic fallback was stopped"));
    drop(reader);
}

#[test]
fn unsupported_lifecycle_stops_before_launch_or_failure_bookkeeping() {
    let fixture = Fixture::new();
    let original = br#"{"current":"0.2.0","bad":[]}"#;
    fs::write(fixture.state_path(), original).unwrap();
    let resource = fixture
        .layout
        .version_dir("0.2.0")
        .join(lucis_rover_services::updates::LIFECYCLE_FILE);
    fs::write(&resource, b"future lifecycle").unwrap();
    assert_eq!(fixture.run().status.code(), Some(1));
    assert_eq!(fs::read(fixture.state_path()).unwrap(), original);
    assert_eq!(fs::read(&resource).unwrap(), b"future lifecycle");
    for version in ["0.1.0", "0.2.0"] {
        assert!(!fixture.layout.root.join(format!("ran-{version}")).exists());
    }
}

#[test]
fn actual_launcher_handoff_survives_early_parent_exit_without_app_cooperation() {
    use lucis_rover_platform::{fs::open_for_update, process::RunningProcess};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    let fixture = Fixture::new();
    fs::write(fixture.state_path(), br#"{"current":"0.1.0","bad":[]}"#).unwrap();
    fixture.layout.mark_healthy("0.1.0").unwrap();
    let mut command = Command::new(fixture.layout.launcher());
    command
        .args([
            "--exact",
            "owned_app_entrypoint",
            "--ignored",
            "--nocapture",
        ])
        .env("LUCIS_ROVER_LAUNCHER_QUIET", "1")
        .env("LUCIS_ROVER_LAUNCHER_TEST_ROOT", &fixture.layout.root)
        .env("LUCIS_ROVER_LAUNCHER_TEST_PAUSE", "1");
    let mut launcher = RunningProcess::start(&mut command, 4096).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while launcher.primary_status().is_none() || !fixture.layout.root.join("ran-0.1.0").exists() {
        assert!(
            Instant::now() < deadline,
            "owned launcher did not hand off its child"
        );
        assert!(launcher.poll().unwrap().is_none());
        thread::sleep(Duration::from_millis(10));
    }
    assert!(launcher.primary_status().unwrap().success());
    let resource = fixture
        .layout
        .version_dir("0.1.0")
        .join(lucis_rover_services::updates::LIFECYCLE_FILE);
    assert!(open_for_update(&resource).is_err());
    fs::write(fixture.layout.root.join("release-app"), b"release").unwrap();
    loop {
        if let Some(status) = launcher.poll().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "owned app did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    drop(open_for_update(&resource).unwrap());
}

#[test]
fn pruning_keeps_current_selection_live_versions_and_untracked_files() {
    use lucis_rover_services::updates::{
        LIFECYCLE_DOCUMENT, LIFECYCLE_FILE, publish_package, use_version,
    };
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    let fixture = Fixture::new();
    for version in ["0.1.0", "0.2.0"] {
        fs::remove_dir_all(fixture.layout.version_dir(version)).unwrap();
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in [
        (APP_EXE, b"owned app".as_slice()),
        ("helper.exe", b"owned helper".as_slice()),
        (LIFECYCLE_FILE, LIFECYCLE_DOCUMENT),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    for version in ["0.1.0", "0.2.0", "0.3.0", "0.4.0"] {
        publish_package(&fixture.layout.root, version, &bytes, APP_EXE)
            .unwrap_or_else(|error| panic!("Owned version {version} publication failed: {error}"));
    }
    let mut state = fixture.layout.load().unwrap();
    state.select("0.3.0").unwrap();
    state.save().unwrap();
    let selected = fs::read(fixture.state_path()).unwrap();
    let live = use_version(&fixture.layout.root, "0.2.0").unwrap();
    let downloads = fixture.layout.root.join("downloads");
    let partial = fixture.layout.app_dir().join("foreign.partial");
    fs::create_dir(&downloads).unwrap();
    fs::create_dir(&partial).unwrap();
    fs::write(downloads.join("proof.zip"), b"untracked download").unwrap();
    fs::write(partial.join("proof"), b"untracked partial").unwrap();
    let cleaned = fixture.layout.prune("0.1.0", 0).unwrap();
    assert_eq!(cleaned.removed, ["0.4.0"]);
    assert!(
        cleaned
            .notes
            .iter()
            .any(|note| note.contains("0.2.0") && note.contains("in use"))
    );
    for version in ["0.1.0", "0.2.0", "0.3.0"] {
        assert_eq!(
            fs::read(fixture.layout.version_dir(version).join("helper.exe")).unwrap(),
            b"owned helper"
        );
    }
    drop(live);
    let helper =
        FileReference::open_snapshot(&fixture.layout.version_dir("0.2.0").join("helper.exe"))
            .unwrap();
    assert!(fixture.layout.prune("0.1.0", 0).unwrap().removed.is_empty());
    assert!(!fixture.layout.version_exe("0.2.0").exists());
    drop(helper);
    assert_eq!(
        fixture.layout.prune("0.1.0", 10).unwrap().removed,
        ["0.2.0"]
    );
    assert_eq!(
        fs::read(downloads.join("proof.zip")).unwrap(),
        b"untracked download"
    );
    assert_eq!(
        fs::read(partial.join("proof")).unwrap(),
        b"untracked partial"
    );
    assert_eq!(fs::read(fixture.state_path()).unwrap(), selected);
    let corrupt = b"{retained invalid versions";
    fs::write(fixture.state_path(), corrupt).unwrap();
    assert!(fixture.layout.prune("0.1.0", 0).is_err());
    assert_eq!(fs::read(fixture.state_path()).unwrap(), corrupt);
    assert_eq!(
        fs::read(fixture.layout.version_exe("0.3.0")).unwrap(),
        b"owned app"
    );
}

#[test]
fn health_acknowledgment_preserves_foreign_file_and_hard_link_bytes() {
    let fixture = Fixture::new();
    let ordinary = fixture.layout.version_dir("0.1.0").join(".started-ok");
    let target = fixture.layout.root.join("foreign-health-data");
    let linked = fixture.layout.version_dir("0.2.0").join(".started-ok");
    fs::write(&ordinary, b"foreign marker data").unwrap();
    fs::write(&target, b"foreign hard-linked data").unwrap();
    fs::hard_link(&target, &linked).unwrap();
    let ordinary_result = fixture.layout.mark_healthy("0.1.0");
    let linked_result = fixture.layout.mark_healthy("0.2.0");
    assert_eq!(
        fs::read(&ordinary).unwrap(),
        b"foreign marker data",
        "Startup acknowledgment replaced foreign bytes: {ordinary_result:?}"
    );
    assert_eq!(
        fs::read(&target).unwrap(),
        b"foreign hard-linked data",
        "Startup acknowledgment changed a different hard-link name: {linked_result:?}"
    );
    assert!(ordinary_result.is_err() && linked_result.is_err());
}

#[test]
fn health_acknowledgment_retains_literal_parent_identity() {
    use lucis_rover_platform::fs::os_path;

    let fixture = Fixture::new();
    let native = Layout::new(fixture.layout.root.join("native. "));
    let alias = Layout::new(fixture.layout.root.join("native"));
    for layout in [&native, &alias] {
        fs::create_dir_all(os_path(&layout.version_dir("0.1.0"))).unwrap();
    }
    let alias_marker = alias.version_dir("0.1.0").join(".started-ok");
    fs::write(&alias_marker, b"foreign display-alias data").unwrap();
    let result = native.mark_healthy("0.1.0");
    let alias_bytes = fs::read(&alias_marker).unwrap();
    let native_bytes = fs::read(os_path(&native.version_dir("0.1.0").join(".started-ok")));
    fs::remove_dir_all(os_path(&native.root)).unwrap();
    assert_eq!(
        alias_bytes, b"foreign display-alias data",
        "Startup acknowledgment wrote to a different display alias: {result:?}"
    );
    result.unwrap();
    assert!(native_bytes.unwrap().is_empty());
}

#[test]
fn health_inspection_errors_never_launch_or_mark_a_version_failed() {
    let fixture = Fixture::new();
    let original = br#"{"current":"0.2.0","bad":[]}"#;
    fs::write(fixture.state_path(), original).unwrap();
    let marker = fixture.layout.version_dir("0.2.0").join(".started-ok");
    fs::write(&marker, b"foreign startup marker").unwrap();
    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(fs::read(fixture.state_path()).unwrap(), original);
    assert_eq!(fs::read(&marker).unwrap(), b"foreign startup marker");
    for version in ["0.1.0", "0.2.0"] {
        assert!(!fixture.layout.root.join(format!("ran-{version}")).exists());
    }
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
    if std::env::var_os("LUCIS_ROVER_LAUNCHER_TEST_PAUSE").is_some() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !root.join("release-app").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "owned parent did not release its app"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    if version == "0.1.0" {
        layout.mark_healthy(version).unwrap();
    }
}
