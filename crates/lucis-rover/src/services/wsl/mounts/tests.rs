use super::*;
use std::{collections::VecDeque, os::windows::process::ExitStatusExt};

enum Step {
    Read(&'static str, Result<Output, RunError>),
    Write(&'static str, Result<MutationOutput, RunError>),
    Helper(bool, crate::winhelper::Completion<String>),
}

struct Fake {
    steps: VecDeque<Step>,
    writes: Vec<Vec<String>>,
}

impl Fake {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: steps.into(),
            writes: vec![],
        }
    }

    fn done(&self) {
        assert!(
            self.steps.is_empty(),
            "{} expected calls were not made",
            self.steps.len()
        );
    }

    fn read_step(&mut self, distro: &str, args: &[&str]) -> Result<Output, RunError> {
        assert_eq!(distro, "Ubuntu");
        let Some(Step::Read(expected, result)) = self.steps.pop_front() else {
            panic!("Unexpected read: {args:?}")
        };
        assert_eq!(key(args), expected);
        result
    }
}

fn key<'a>(args: &'a [&str]) -> &'a str {
    if args[0] == "findmnt" {
        args[args.len() - 1]
    } else {
        args[0]
    }
}

impl Bridge for Fake {
    fn start(&mut self, distro: &str) -> Result<Output, RunError> {
        self.read_step(distro, &["uname", "-r"])
    }

    fn read(&mut self, distro: &str, args: &[&str]) -> Result<Output, RunError> {
        assert_ne!(
            args,
            ["uname", "-r"],
            "the kernel check may boot WSL, so it must use the start time limit"
        );
        self.read_step(distro, args)
    }

    fn mutate(&mut self, distro: &str, args: &[&str]) -> Result<MutationOutput, RunError> {
        assert_eq!(distro, "Ubuntu");
        self.writes
            .push(args.iter().map(|arg| (*arg).to_owned()).collect());
        let Some(Step::Write(expected, result)) = self.steps.pop_front() else {
            panic!("Unexpected Linux mutation: {args:?}")
        };
        assert_eq!(key(args), expected);
        result
    }

    fn helper(&mut self, action: HelperAction) -> crate::winhelper::Completion<String> {
        let attach = match &action {
            HelperAction::AttachLinuxDisk { disk } => {
                assert_eq!(disk.number, 3);
                assert_eq!(disk.device_id, r"TEST\DISK3");
                true
            }
            HelperAction::DetachLinuxDisk { disk } => {
                assert_eq!(disk.number, 3);
                assert_eq!(disk.device_id, r"TEST\DISK3");
                false
            }
            action => panic!("Unexpected helper action: {action:?}"),
        };
        let Some(Step::Helper(expected, completion)) = self.steps.pop_front() else {
            panic!("Unexpected helper mutation: {action:?}")
        };
        assert_eq!(attach, expected);
        completion
    }

    fn verify_disk(&mut self, disk: &DiskRef, _prevent_windows_mount: bool) -> Result<(), String> {
        if disk.number == 3 && disk.size == 1000 && disk.device_id == r"TEST\DISK3" {
            Ok(())
        } else {
            Err("The physical disk identity changed.".into())
        }
    }
}

fn output(code: u32, text: &str) -> Output {
    Output {
        status: std::process::ExitStatus::from_raw(code),
        stdout: text.as_bytes().to_vec(),
        stderr: vec![],
    }
}

fn read(name: &'static str, text: &str) -> Step {
    Step::Read(name, Ok(output(0, text)))
}

fn kernel() -> Step {
    read("uname", "5.15.167.4-microsoft-standard-WSL2")
}

fn absent() -> Step {
    Step::Read("SOURCE", Ok(output(1, "")))
}

fn write(name: &'static str, truncated: bool) -> Step {
    Step::Write(
        name,
        Ok(MutationOutput {
            output: output(0, ""),
            truncated,
        }),
    )
}

fn not_started(name: &'static str) -> Step {
    Step::Write(
        name,
        Err(RunError::Start {
            program: "owned fake wsl.exe".into(),
            source: std::io::ErrorKind::NotFound.into(),
        }),
    )
}

fn helper(attach: bool, late_error: bool) -> Step {
    Step::Helper(
        attach,
        crate::winhelper::Completion {
            result: Ok(if attach {
                "confirmed attach"
            } else {
                "confirmed detach"
            }
            .into()),
            exit_error: late_error.then(|| "helper exited with code 7".into()),
        },
    )
}

fn devices(fs: &str, other_mounted: bool) -> Step {
    read("lsblk", &serde_json::json!({
        "blockdevices": [{
            "name": "sdc", "type": "disk", "size": 1000, "serial": "fake-serial",
            "children": [
                {"name": "sdc1", "type": "part", "partn": 1, "start": 0, "size": 900, "fstype": fs, "mountpoints": [null]},
                {"name": "sdc2", "type": "part", "partn": 2, "start": 2, "size": 100, "fstype": "ext4",
                    "mountpoints": if other_mounted { vec![Some("/other")] } else { vec![None] }}
            ]
        }]
    }).to_string())
}

fn disk() -> (Disk, Partition) {
    use lucis_rover_storage::{BusKind, Health, MediaKind, PartitionStyle, parttype::PartType};
    let partition = Partition {
        number: 1,
        offset: 0,
        length: 900,
        ptype: PartType::Mbr(0x83),
        name: "owned fake".into(),
        probed: None,
    };
    (
        Disk {
            number: 3,
            device_id: "TEST\\DISK3".into(),
            model: "owned fake".into(),
            serial: "fake-serial".into(),
            bus: BusKind::Usb,
            media: MediaKind::Unknown,
            removable: true,
            size: 1000,
            sector_size: 512,
            style: PartitionStyle::Mbr,
            usable: (0, 1000),
            partitions: vec![partition.clone()],
            health: Health::Unknown,
            image: None,
        },
        partition,
    )
}

#[test]
fn stale_host_disk_identity_stops_before_wsl_disk_or_partition_work() {
    let (mut disk, part) = disk();
    disk.device_id = r"TEST\REPLACED".into();
    let mut fake = Fake::new(vec![kernel()]);
    let outcome = mount("Ubuntu", &disk, &part, false, &mut fake);
    assert!(
        outcome
            .result
            .unwrap_err()
            .contains("physical disk identity changed")
    );
    fake.done();
    assert!(fake.writes.is_empty());
}

#[test]
fn successful_mount_retains_helper_and_output_warnings_and_uses_actual_access_mode() {
    let (disk, part) = disk();
    let mut fake = Fake::new(vec![
        kernel(),
        read("lsblk", r#"{"blockdevices":[]}"#),
        helper(true, true),
        devices("ext4", false),
        absent(),
        write("mkdir", false),
        write("mount", true),
        read("OPTIONS", "ro,noload"),
    ]);
    let outcome = mount("Ubuntu", &disk, &part, true, &mut fake);
    fake.done();
    assert_eq!(outcome.result.unwrap(), (mount_path("Ubuntu", 3, 1), false));
    assert!(!outcome.uncertain);
    assert!(
        outcome
            .notices
            .iter()
            .any(|message| message.contains("allowed to finish"))
    );
    assert!(
        outcome
            .notices
            .iter()
            .any(|message| message.contains("confirmed attach"))
    );
    assert_eq!(outcome.errors, ["helper exited with code 7"]);
    assert!(fake.writes[1].iter().any(|arg| arg == "rw,noatime"));
}

#[test]
fn uncertain_mount_execution_cannot_trigger_detachment_or_automatic_replay() {
    for result in [
        Err(RunError::Io {
            operation: "read fake output",
            source: std::io::Error::other("lost command channel"),
        }),
        Ok(MutationOutput {
            output: output(1, "partially completed"),
            truncated: false,
        }),
    ] {
        let (disk, part) = disk();
        let mut fake = Fake::new(vec![
            kernel(),
            read("lsblk", r#"{"blockdevices":[]}"#),
            helper(true, false),
            devices("ext4", false),
            absent(),
            write("mkdir", false),
            Step::Write("mount", result),
        ]);
        let outcome = mount("Ubuntu", &disk, &part, false, &mut fake);
        fake.done();
        assert!(outcome.uncertain);
        let error = outcome.result.unwrap_err();
        assert!(error.contains("left attached"));
        assert!(error.contains("No automatic replay"));
        assert_eq!(fake.writes.len(), 2);
    }
}

#[test]
fn uncertain_remount_does_not_issue_a_second_mount_to_restore_the_old_mode() {
    let (disk, part) = disk();
    let mut fake = Fake::new(vec![
        kernel(),
        devices("ext4", false),
        read("SOURCE", "/dev/sdc1"),
        read("OPTIONS", "ro,noload"),
        write("umount", false),
        Step::Write(
            "mount",
            Err(RunError::Io {
                operation: "read fake output",
                source: std::io::Error::other("unconfirmed"),
            }),
        ),
    ]);
    let outcome = remount("Ubuntu", &disk, &part, true, &mut fake);
    fake.done();
    assert!(outcome.uncertain);
    assert!(
        outcome
            .result
            .unwrap_err()
            .contains("not automatically remounted")
    );
    assert_eq!(fake.writes.len(), 2);
}

#[test]
fn missing_or_foreign_remount_targets_never_create_directories_or_mutate_mounts() {
    for source in [absent(), read("SOURCE", "/dev/foreign")] {
        let (disk, part) = disk();
        let mut fake = Fake::new(vec![kernel(), devices("ext4", false), source]);
        let outcome = remount("Ubuntu", &disk, &part, true, &mut fake);
        fake.done();
        assert!(outcome.result.is_err() && !outcome.uncertain);
        assert!(fake.writes.is_empty());
    }
}

#[test]
fn unmount_preserves_other_mounts_and_retains_late_confirmed_detachment_errors() {
    for other in [false, true] {
        let (disk, part) = disk();
        let mut steps = vec![
            kernel(),
            devices("ext4", false),
            read("SOURCE", "/dev/sdc1"),
            write("umount", false),
            devices("ext4", other),
        ];
        if !other {
            steps.push(helper(false, true));
        }
        let mut fake = Fake::new(steps);
        let outcome = unmount("Ubuntu", &disk, &part, &mut fake);
        fake.done();
        let message = outcome.result.unwrap();
        assert_eq!(message.contains("remains attached"), other);
        assert_eq!(outcome.errors.is_empty(), other);
        assert!(!outcome.uncertain);
    }
}

#[test]
fn pre_mutation_cleanup_requires_verified_unused_owned_attachment_and_retains_failures() {
    for failed_probe in [false, true] {
        let (disk, part) = disk();
        let mut steps = vec![
            kernel(),
            read("lsblk", r#"{"blockdevices":[]}"#),
            helper(true, false),
            devices("crypto_LUKS", false),
        ];
        if failed_probe {
            steps.push(Step::Read("lsblk", Err(RunError::TimedOut)));
        } else {
            steps.extend([devices("crypto_LUKS", false), helper(false, false)]);
        }
        let mut fake = Fake::new(steps);
        let outcome = mount("Ubuntu", &disk, &part, false, &mut fake);
        fake.done();
        let error = outcome.result.unwrap_err();
        assert!(error.contains("unsupported"));
        assert_eq!(
            error.contains("cleanup couldn't be confirmed"),
            failed_probe
        );
        assert_eq!(outcome.uncertain, failed_probe);
        assert!(fake.writes.is_empty());
    }
}

#[test]
fn failed_attachment_and_invalid_distro_cannot_continue_to_linux_mutations() {
    let (disk, part) = disk();
    let mut fake = Fake::new(vec![
        kernel(),
        read("lsblk", r#"{"blockdevices":[]}"#),
        Step::Helper(
            true,
            crate::winhelper::Completion::new(Err("attachment unconfirmed".into())),
        ),
    ]);
    let outcome = mount("Ubuntu", &disk, &part, false, &mut fake);
    fake.done();
    assert!(
        outcome.uncertain
            && outcome
                .result
                .unwrap_err()
                .contains("attachment unconfirmed")
    );
    let mut empty = Fake::new(vec![]);
    let outcome = mount("../Ubuntu", &disk, &part, false, &mut empty);
    assert!(outcome.result.unwrap_err().contains("invalid"));
    empty.done();
}

#[test]
fn known_not_started_first_mutation_can_release_only_our_verified_unused_attachment() {
    let (disk, part) = disk();
    let mut fake = Fake::new(vec![
        kernel(),
        read("lsblk", r#"{"blockdevices":[]}"#),
        helper(true, false),
        devices("ext4", false),
        absent(),
        not_started("mkdir"),
        devices("ext4", false),
        helper(false, false),
    ]);
    let outcome = mount("Ubuntu", &disk, &part, false, &mut fake);
    fake.done();
    assert!(outcome.result.is_err() && !outcome.uncertain);
    assert!(
        outcome
            .notices
            .iter()
            .any(|message| message == "confirmed detach")
    );
}

#[test]
fn known_not_started_remount_recovers_only_an_unoccupied_target_and_verifies_the_old_mode() {
    for occupied in [false, true] {
        let (disk, part) = disk();
        let mut steps = vec![
            kernel(),
            devices("ext4", false),
            read("SOURCE", "/dev/sdc1"),
            read("OPTIONS", "ro,noload"),
            write("umount", false),
            not_started("mount"),
        ];
        if occupied {
            steps.push(read("SOURCE", "/dev/sdc1"));
        } else {
            steps.extend([
                absent(),
                write("mount", false),
                read("OPTIONS", "ro,noload"),
            ]);
        }
        let mut fake = Fake::new(steps);
        let outcome = remount("Ubuntu", &disk, &part, true, &mut fake);
        fake.done();
        let error = outcome.result.unwrap_err();
        assert_eq!(error.contains("original mode was restored"), !occupied);
        assert_eq!(outcome.uncertain, occupied);
        if !occupied {
            assert!(fake.writes[2].iter().any(|arg| arg == "ro,noload"));
        }
    }
}

#[test]
fn failed_access_verification_after_a_successful_mount_preserves_uncertain_state() {
    for changing_mode in [false, true] {
        let (disk, part) = disk();
        let mut steps = vec![kernel(), devices("ext4", false)];
        if changing_mode {
            steps.extend([
                read("SOURCE", "/dev/sdc1"),
                read("OPTIONS", "ro,noload"),
                write("umount", false),
            ]);
        } else {
            steps.extend([devices("ext4", false), absent(), write("mkdir", false)]);
        }

        steps.extend([
            write("mount", false),
            Step::Read("OPTIONS", Err(RunError::TimedOut)),
        ]);
        let mut fake = Fake::new(steps);
        let outcome = if changing_mode {
            remount("Ubuntu", &disk, &part, true, &mut fake)
        } else {
            mount("Ubuntu", &disk, &part, true, &mut fake)
        };
        fake.done();
        assert!(outcome.uncertain);
        assert!(
            outcome
                .result
                .unwrap_err()
                .contains("Earlier Linux changes may have completed")
        );
    }
}

#[test]
fn read_only_checks_settle_present_and_absent_mounts_without_writes_or_attachments() {
    for mode in 0..3 {
        let (disk, part) = disk();
        let inventory = if mode == 2 {
            read("lsblk", r#"{"blockdevices":[]}"#)
        } else {
            devices("ext4", false)
        };
        let mut steps = vec![kernel(), inventory];
        if mode == 0 {
            steps.extend([read("SOURCE", "/dev/sdc1"), read("OPTIONS", "rw,noatime")]);
        } else {
            steps.push(absent());
        }
        let mut fake = Fake::new(steps);
        let outcome = check("Ubuntu", &disk, &part, &mut fake);
        fake.done();
        assert_eq!(
            outcome.result.unwrap(),
            if mode == 0 { Some(true) } else { None }
        );
        assert!(!outcome.uncertain && fake.writes.is_empty());
    }
}

#[test]
fn read_only_checks_never_adopt_foreign_mount_sources_or_empty_success_output() {
    for attached in [false, true] {
        for source in ["/dev/foreign", ""] {
            let (disk, part) = disk();
            let inventory = if attached {
                devices("ext4", false)
            } else {
                read("lsblk", r#"{"blockdevices":[]}"#)
            };
            let mut fake = Fake::new(vec![kernel(), inventory, read("SOURCE", source)]);
            assert!(check("Ubuntu", &disk, &part, &mut fake).result.is_err());
            fake.done();
            assert!(fake.writes.is_empty());
        }
    }
}

/// Removes a helper copied next to the test binary for the live test.
struct CopiedHelper(Option<PathBuf>);

impl Drop for CopiedHelper {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Needs elevation, a WSL 2 distribution (`LUCIS_ROVER_WSL_TEST_DISTRO`) and a disposable VHDX
/// attached to Windows (`LUCIS_ROVER_WSL_TEST_VHD`) whose only partition is ext4 holding
/// `lucis-wsl-probe.txt` (`wsl probe`). The built helper is copied next to the test binary.
#[test]
#[ignore = "attaches a disposable disk to WSL; requires elevation, LUCIS_ROVER_WSL_TEST_VHD and LUCIS_ROVER_WSL_TEST_DISTRO"]
fn live_ext4_partition_mounts_reads_remounts_writes_and_detaches() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("Set {name}"));
    let image = var("LUCIS_ROVER_WSL_TEST_VHD");
    let distro = var("LUCIS_ROVER_WSL_TEST_DISTRO");
    let stop = AtomicBool::new(false);
    let distros = distributions(&stop).unwrap();
    assert!(distros.contains(&distro), "{distros:?}");

    let exe = std::env::current_exe().unwrap();
    let helper = exe.with_file_name("lucis-rover-helper.exe");
    let _copied = if helper.is_file() {
        CopiedHelper(None)
    } else {
        let built = exe
            .ancestors()
            .skip(1)
            .map(|dir| dir.join("lucis-rover-helper.exe"))
            .find(|candidate| candidate.is_file())
            .expect("build lucis-rover-helper first");
        std::fs::copy(&built, &helper).unwrap();
        CopiedHelper(Some(helper))
    };

    let snap = crate::winstorage::snapshot();
    let disk = snap
        .disks
        .iter()
        .find(|d| {
            d.image
                .as_deref()
                .is_some_and(|i| i.eq_ignore_ascii_case(&image))
        })
        .expect("the test image is attached to Windows");
    let partition = disk
        .partitions
        .iter()
        .max_by_key(|p| p.length)
        .expect("the image's partition");

    let mounted = mount_partition(&distro, disk, partition, false);
    let (path, writable) = mounted.result.unwrap();
    assert!(!writable);
    assert_eq!(
        std::fs::read(path.join("lucis-wsl-probe.txt")).unwrap(),
        b"wsl probe"
    );
    assert_eq!(
        check_partition(&distro, disk, partition).result.unwrap(),
        Some(false)
    );

    let (path, writable) = remount_partition(&distro, disk, partition, true)
        .result
        .unwrap();
    assert!(writable);
    let written = path.join("written from windows.txt");
    std::fs::write(&written, b"written").unwrap();
    let (on, linux) = linux_location(&written).unwrap();
    assert_eq!(on, distro);
    let meta = linux_meta(&distro, &linux, &stop).unwrap();
    assert_eq!(meta.kind, "regular file");
    assert!(meta.fs.starts_with("ext"), "{}", meta.fs);

    let unmounted = unmount_partition(&distro, disk, partition);
    assert!(unmounted.result.unwrap().contains("detached"));
    assert_eq!(
        check_partition(&distro, disk, partition).result.unwrap(),
        None
    );
}
