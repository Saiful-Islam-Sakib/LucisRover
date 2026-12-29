#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use std::{
    ffi::OsStr,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Output},
    time::Duration,
};

use lucis_rover_platform::process::{self, MAX_OUTPUT, MutationOutput, RunError};
use lucis_rover_platform::storage::admin::{
    remove_mount_point, set_mount_point, validate_linux_disk, windows_system_disks,
};
use lucis_rover_platform::system_info::{SystemTool, system_tool};
use lucis_rover_storage::helper::{
    HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest, HelperResponse, MAX_REQUEST_BYTES,
    MAX_RESPONSE_BYTES,
};

mod diskadmin;

fn main() -> std::process::ExitCode {
    if let Some(dir) = lucis_rover_services::logging::default_dir() {
        lucis_rover_services::logging::init(dir, "LucisRover.Helper", Default::default());
    }
    match serve() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            lucis_rover_services::log!(Error, "{error}");
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn serve() -> Result<(), String> {
    lucis_rover_launcher::retain_running_version().map_err(|error| error.to_string())?;
    let mut args = std::env::args_os().skip(1);
    let drives = match args.next().as_deref() {
        Some(a) if a == OsStr::new("--pipe") => None,
        Some(a) if a == OsStr::new("--index-pipe") => {
            let list = args
                .next()
                .and_then(|d| d.into_string().ok())
                .unwrap_or_default();
            if list.is_empty() || list.len() > 26 || !list.chars().all(|c| c.is_ascii_uppercase()) {
                return Err("Invalid drives to index.".into());
            }
            Some(list)
        }
        _ => return Err("The storage helper must be started by Lucis Rover.".into()),
    };
    let Some(pipe_name) = args.next() else {
        return Err("The storage helper was not given a communication pipe.".into());
    };
    if args.next().is_some() {
        return Err("Unexpected storage helper arguments.".into());
    }
    let mut file = connect_pipe(&pipe_name)?;
    match drives {
        Some(list) => send_file_tables(&mut file, &list),
        None => serve_request(&mut file),
    }
}

/// Streams the MFT records of each drive in `list` (read-only enumeration).
fn send_file_tables(file: &mut File, list: &str) -> Result<(), String> {
    let send = |e: std::io::Error| format!("Couldn't send the file table: {e}");
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    for drive in list.chars() {
        let mut write_err = None;
        let result = lucis_rover_index::ntfs::enumerate(drive, |rec| {
            match lucis_rover_index::ntfs::write_record(&mut out, &rec) {
                Ok(()) => true,
                Err(e) => {
                    write_err = Some(e);
                    false
                }
            }
        });
        if let Some(e) = write_err {
            return Err(send(e));
        }
        lucis_rover_index::ntfs::write_end(&mut out, result.err().as_deref()).map_err(send)?;
    }
    out.flush().map_err(send)
}

fn connect_pipe(pipe_name: &OsStr) -> Result<File, String> {
    lucis_rover_platform::pipe::connect_client(pipe_name)
}

fn serve_request(file: &mut File) -> Result<(), String> {
    let response = match request_from_reader(&mut *file) {
        Ok(request) => {
            lucis_rover_services::log!(Information, "Request: {:?}", request.action);
            process_request(request)
        }
        Err(message) => HelperResponse { ok: false, message },
    };
    if response.ok {
        lucis_rover_services::log!(Information, "Done: {}", response.message);
    } else {
        lucis_rover_services::log!(Error, "Failed: {}", response.message);
    }
    let bytes = response_bytes(response)?;
    file.write_all(&bytes)
        .map_err(|e| format!("Couldn't send the result to the app: {e}"))?;
    file.flush()
        .map_err(|e| format!("Couldn't finish the response: {e}"))?;
    Ok(())
}

fn request_from_reader(reader: impl Read) -> Result<HelperRequest, String> {
    let mut line = Vec::new();
    BufReader::new(reader)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|error| format!("Couldn't read the storage request: {error}"))?;
    if line.len() > MAX_REQUEST_BYTES {
        return Err("The storage request is too large.".into());
    }
    if !line.ends_with(b"\n") {
        return Err("No complete storage request frame was received; nothing was started.".into());
    }
    serde_json::from_slice(&line).map_err(|error| format!("Invalid storage request: {error}"))
}

fn response_bytes(response: HelperResponse) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec(&response)
        .map_err(|error| format!("Couldn't encode the helper response: {error}"))?;
    if bytes.len() >= MAX_RESPONSE_BYTES {
        bytes = serde_json::to_vec(&HelperResponse {
            ok: response.ok,
            message: if response.ok {
                "The storage action completed, but its response exceeded its byte limit. Refresh to inspect the result."
            } else {
                "The storage helper error exceeded its byte limit. The action may have partially completed; rescan before retrying."
            }.into(),
        })
        .map_err(|error| format!("Couldn't encode the bounded helper error: {error}"))?;
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn process_request(request: HelperRequest) -> HelperResponse {
    if request.version != HELPER_PROTOCOL_VERSION {
        return HelperResponse {
            ok: false,
            message: format!("Unsupported helper protocol version {}.", request.version),
        };
    }
    let answer = match &request.action {
        HelperAction::ReadDriveHealth { disk } => Some(read_drive_health(disk)),
        HelperAction::AttachLinuxDisk { disk } => Some(change_linux_disk(disk, true)),
        HelperAction::DetachLinuxDisk { disk } => Some(change_linux_disk(disk, false)),
        HelperAction::FormatPartition { .. }
        | HelperAction::CreatePartition { .. }
        | HelperAction::DeletePartition { .. }
        | HelperAction::ResizePartition { .. }
        | HelperAction::InitializeDisk { .. } => Some(diskadmin::run(&request.action)),
        _ => None,
    };
    if let Some(answer) = answer {
        return match answer {
            Ok(message) => HelperResponse { ok: true, message },
            Err(message) => HelperResponse { ok: false, message },
        };
    }
    let result = match request.action {
        HelperAction::SetMountPoint {
            volume_path,
            mount_point,
        } => set_mount_point(&volume_path, &mount_point),
        HelperAction::RemoveMountPoint {
            volume_path,
            mount_point,
        } => remove_mount_point(&volume_path, &mount_point),
        _ => unreachable!("answered above"),
    };
    match result {
        Ok(()) => HelperResponse {
            ok: true,
            message: "Storage mount point updated.".into(),
        },
        Err(message) => HelperResponse { ok: false, message },
    }
}

/// Reads Windows' reliability counters for one disk (needs admin) and returns them as a JSON
/// `SmartReport`. Read-only.
fn read_drive_health(disk: &lucis_rover_storage::helper::DiskRef) -> Result<String, String> {
    read_drive_health_using(disk, |command, timeout, limit| {
        process::capture_bytes(command, timeout, None, limit)
    })
}

fn read_drive_health_using(
    disk: &lucis_rover_storage::helper::DiskRef,
    run: impl FnOnce(&mut Command, Duration, usize) -> Result<Output, RunError>,
) -> Result<String, String> {
    let script = "$d = Get-Disk -Number ([uint32]$env:LR_DISK); \
         if ($d.Size -ne [uint64]$env:LR_DISK_SIZE) { throw 'The physical disk changed since it was selected.' }; \
         $w = @(Get-CimInstance -ClassName Win32_DiskDrive | Where-Object { $_.Index -eq $d.Number }); \
         if ($w.Count -ne 1 -or -not $env:LR_DEVICE_ID -or $w[0].PNPDeviceID -ine $env:LR_DEVICE_ID) { throw 'The physical disk identity changed since it was selected.' }; \
         $d = Get-PhysicalDisk | Where-Object { $_.DeviceId -eq $env:LR_DISK }; \
         if (-not $d) { exit 2 }; \
         $d | Get-StorageReliabilityCounter | Select-Object Temperature, TemperatureMax, \
         Wear, PowerOnHours, ReadErrorsTotal, ReadErrorsUncorrected, WriteErrorsTotal, \
         WriteErrorsUncorrected, StartStopCycleCount, LoadUnloadCycleCount | \
         ConvertTo-Json -Compress";
    let mut command = Command::new(system_tool(SystemTool::PowerShell)?);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("LR_DISK", disk.number.to_string())
        .env("LR_DISK_SIZE", disk.size.to_string())
        .env("LR_DEVICE_ID", &disk.device_id);
    let output = run(&mut command, Duration::from_secs(30), MAX_OUTPUT)
        .map_err(|error| format!("Couldn't read the drive's health counters: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Windows couldn't read this drive's health counters. {}",
            process_message(&output.stderr, &output.stdout)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let counters: lucis_rover_storage::smart::ReliabilityCounters =
        serde_json::from_str(text.trim())
            .map_err(|_| "This drive doesn't report health counters to Windows.".to_owned())?;
    let report = lucis_rover_storage::smart::SmartReport::from(counters);
    serde_json::to_string(&report).map_err(|e| e.to_string())
}

const TRUNCATED_OUTPUT: &str =
    "Additional command output was discarded at its byte limit; the command was allowed to finish.";

fn run_mutating_command(command: &mut Command) -> Result<MutationOutput, String> {
    run_mutating_command_using(command, process::capture_mutation)
}

/// `wsl --mount/--unmount` can hang with WSL itself; stopping the Windows client is reported as
/// unconfirmed, so it gets a limit. Disk formatting and partitioning never do.
const WSL_DISK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5 * 60);

fn run_mutating_command_using(
    command: &mut Command,
    run: impl FnOnce(&mut Command, usize) -> Result<MutationOutput, RunError>,
) -> Result<MutationOutput, String> {
    run(command, MAX_OUTPUT).map_err(|error| format!(
        "Couldn't complete the storage command: {error} Its effects are unconfirmed; rescan before retrying."
    ))
}

fn mutation_message(output: &MutationOutput) -> String {
    let message = process_message(&output.output.stderr, &output.output.stdout);
    if output.truncated {
        format!("{message} {TRUNCATED_OUTPUT}")
    } else {
        message
    }
}

fn linux_disk_command(disk_number: u32, attach: bool) -> Result<Command, String> {
    let path = format!(r"\\.\PHYSICALDRIVE{disk_number}");
    let mut command = Command::new(system_tool(SystemTool::Wsl)?);
    if attach {
        command.args(["--mount", &path, "--bare"]);
    } else {
        command.args(["--unmount", &path]);
    }
    Ok(command)
}

fn change_linux_disk(
    disk: &lucis_rover_storage::helper::DiskRef,
    attach: bool,
) -> Result<String, String> {
    validate_linux_disk(disk.number, disk.size, &disk.device_id)?;
    let path = format!(r"\\.\PHYSICALDRIVE{}", disk.number);
    let captured = run_mutating_command_using(
        &mut linux_disk_command(disk.number, attach)?,
        |command, limit| process::capture_mutation_within(command, limit, WSL_DISK_TIMEOUT),
    )
    .map_err(|error| {
        format!("{error} Stopping a Windows WSL client does not prove a Linux-side action stopped.")
    })?;
    if captured.output.status.success() {
        let message = if attach {
            "The physical disk is attached to WSL."
        } else {
            "The physical disk is detached from WSL."
        };
        Ok(if captured.truncated {
            format!("{message} {TRUNCATED_OUTPUT}")
        } else {
            message.into()
        })
    } else if attach {
        Err(format!(
            "WSL couldn't attach {path}. The disk must not be in use by Windows; USB/SD devices and the Windows system disk aren't supported. {}",
            mutation_message(&captured)
        ))
    } else {
        Err(format!(
            "WSL couldn't detach {path}. Confirm no Linux files are open and unmount the filesystem first. {}",
            mutation_message(&captured)
        ))
    }
}

fn process_message(stderr: &[u8], stdout: &[u8]) -> String {
    let bytes = if stderr.is_empty() { stdout } else { stderr };
    let text = process::decode_windows_text(bytes);
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if text.is_empty() {
        "No additional details were provided.".into()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::ExitStatusExt;

    #[test]
    fn mutation_capture_preserves_status_unicode_diagnostics_and_output_limit_notices() {
        let text = "Error: \u{00e9} \u{65e5}\u{5fd7} \u{1f600}";
        for attach in [false, true] {
            let mut command = linux_disk_command(23, attach).unwrap();
            let captured = run_mutating_command_using(&mut command, |command, limit| {
                assert_eq!(command.get_program(), system_tool(SystemTool::Wsl).unwrap());
                let expected = if attach {
                    vec!["--mount", r"\\.\PHYSICALDRIVE23", "--bare"]
                } else {
                    vec!["--unmount", r"\\.\PHYSICALDRIVE23"]
                };
                assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
                assert_eq!(limit, MAX_OUTPUT);
                Ok(MutationOutput {
                    output: Output {
                        status: std::process::ExitStatus::from_raw(7),
                        stdout: vec![],
                        stderr: text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                    },
                    truncated: true,
                })
            })
            .unwrap();
            assert_eq!(captured.output.status.code(), Some(7));
            let message = mutation_message(&captured);
            assert!(message.contains(text));
            assert!(message.contains("allowed to finish"));
        }
    }

    #[test]
    fn mutation_capture_failures_do_not_claim_that_storage_was_unchanged() {
        let error = run_mutating_command_using(&mut Command::new("owned-fake"), |_, _| {
            Err(RunError::Io {
                operation: "read owned fake output",
                source: std::io::Error::other("injected pipe failure"),
            })
        })
        .unwrap_err();
        assert!(error.contains("injected pipe failure"));
        assert!(error.contains("effects are unconfirmed"));
    }

    #[test]
    fn only_a_complete_bounded_request_frame_can_be_dispatched() {
        let request = HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action: HelperAction::ReadDriveHealth {
                disk: lucis_rover_storage::helper::DiskRef {
                    number: 7,
                    size: 1 << 40,
                    device_id: r"SCSI\DISK&VEN_TEST".into(),
                },
            },
        };
        let mut bytes = serde_json::to_vec(&request).unwrap();
        assert!(
            request_from_reader(bytes.as_slice())
                .unwrap_err()
                .contains("complete")
        );
        bytes.push(b'\n');
        assert_eq!(request_from_reader(bytes.as_slice()).unwrap(), request);
        assert!(
            request_from_reader(vec![b'x'; MAX_REQUEST_BYTES + 1].as_slice())
                .unwrap_err()
                .contains("too large")
        );
        for ok in [false, true] {
            let bytes = response_bytes(HelperResponse {
                ok,
                message: "x".repeat(MAX_RESPONSE_BYTES),
            })
            .unwrap();
            assert!(bytes.len() <= MAX_RESPONSE_BYTES && bytes.ends_with(b"\n"));
            let response: HelperResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(response.ok, ok);
            assert!(response.message.contains("byte limit"));
        }
    }

    #[test]
    fn health_commands_use_private_job_capture_with_time_and_output_bounds() {
        let disk = lucis_rover_storage::helper::DiskRef {
            number: 7,
            size: 1 << 40,
            device_id: r"SCSI\DISK&VEN_TEST".into(),
        };
        let json = read_drive_health_using(&disk, |command, timeout, limit| {
            assert_eq!(
                command.get_program(),
                system_tool(SystemTool::PowerShell).unwrap()
            );
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(&args[..3], ["-NoProfile", "-NonInteractive", "-Command"]);
            let script = args[3].to_str().unwrap();
            assert!(script.contains("$_.DeviceId -eq $env:LR_DISK"));
            assert!(script.contains("$w[0].PNPDeviceID -ine $env:LR_DEVICE_ID"));
            assert_eq!(
                command
                    .get_envs()
                    .find(|(key, _)| *key == "LR_DEVICE_ID")
                    .unwrap()
                    .1
                    .unwrap(),
                r"SCSI\DISK&VEN_TEST"
            );
            assert!(script.contains("Get-StorageReliabilityCounter"));
            assert_eq!(timeout, Duration::from_secs(30));
            assert_eq!(limit, MAX_OUTPUT);
            Ok(Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: br#"{"Temperature":35,"ReadErrorsTotal":4}"#.to_vec(),
                stderr: vec![],
            })
        })
        .unwrap();
        let report: lucis_rover_storage::smart::SmartReport = serde_json::from_str(&json).unwrap();
        assert_eq!(report.temperature_c, Some(35));
        assert_eq!(report.read_errors_total, Some(4));
    }

    #[test]
    fn health_capture_and_native_failures_are_explicit() {
        let disk = lucis_rover_storage::helper::DiskRef {
            number: 7,
            size: 1 << 40,
            device_id: r"SCSI\DISK&VEN_TEST".into(),
        };
        for error in [
            RunError::TimedOut,
            RunError::OutputLimit { limit: MAX_OUTPUT },
        ] {
            let expected = error.to_string();
            let message = read_drive_health_using(&disk, |_, _, _| Err(error)).unwrap_err();
            assert!(message.contains(&expected));
        }
        let error = read_drive_health_using(&disk, |_, _, _| {
            Ok(Output {
                status: std::process::ExitStatus::from_raw(2),
                stdout: vec![],
                stderr: vec![],
            })
        })
        .unwrap_err();
        assert!(error.contains("Windows couldn't read"));
        assert!(error.contains("No additional details"));
    }

    #[test]
    fn invalid_requests_do_not_reach_windows_mount_apis() {
        let response = process_request(HelperRequest {
            version: HELPER_PROTOCOL_VERSION + 1,
            action: HelperAction::RemoveMountPoint {
                volume_path: r"\\?\Volume{00000000-0000-0000-0000-000000000001}\".into(),
                mount_point: r"C:\".into(),
            },
        });
        assert!(!response.ok);
        assert!(response.message.contains("version"));

        let response = process_request(HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action: HelperAction::SetMountPoint {
                volume_path: r"\\.\PhysicalDrive0".into(),
                mount_point: r"R:\".into(),
            },
        });
        assert!(!response.ok);
        assert!(response.message.contains("volume identifier"));
    }
}
