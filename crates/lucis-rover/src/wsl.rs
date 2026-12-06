//! Linux partition access through WSL 2: read-only by default, read-write when asked.

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Output},
};

use lucis_rover_storage::{Disk, Partition};
use serde::Deserialize;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize)]
struct BlockDevice {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    size: Option<u64>,
    partn: Option<u32>,
    fstype: Option<String>,
    mountpoints: Option<Vec<Option<String>>>,
    children: Option<Vec<BlockDevice>>,
}

pub fn distributions() -> Result<Vec<String>, String> {
    let output = Command::new("wsl.exe")
        .args(["--list", "--quiet"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Couldn't query WSL distributions: {e}"))?;
    if !output.status.success() {
        return Err(format!("WSL isn't available: {}", process_message(&output)));
    }
    Ok(parse_distributions(&output.stdout))
}

fn parse_distributions(bytes: &[u8]) -> Vec<String> {
    let mut names: Vec<_> = decode_output(bytes)
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches('\u{feff}')
                .trim_start_matches("* ")
        })
        .filter(|name| !name.is_empty() && !internal_distribution(name))
        .map(str::to_owned)
        .collect();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// Mounts a Linux partition in `distro` and returns its Windows path and whether it ended up
/// writable (an existing mount is reused as it is).
pub fn mount_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    writable: bool,
) -> Result<(PathBuf, bool), String> {
    validate_distro(distro)?;
    verify_wsl2(distro)?;
    let mount_point = mount_point(disk.number, partition.number);
    let already_attached = linux_disk(distro, disk.size)?.is_some();
    let mut attached_by_us = false;
    if !already_attached {
        let attach = crate::winhelper::perform(lucis_rover_storage::helper::HelperRequest {
            version: lucis_rover_storage::helper::HELPER_PROTOCOL_VERSION,
            action: lucis_rover_storage::helper::HelperAction::AttachLinuxDisk {
                disk_number: disk.number,
            },
        });
        match attach {
            Ok(_) => attached_by_us = true,
            Err(error) => {
                if linux_disk(distro, disk.size)?.is_none() {
                    return Err(error);
                }
            }
        }
    }
    let result = (|| {
        let (device, fs) = linux_partition(distro, disk, partition)?;
        if !ensure_mountpoint_available(distro, &device, &mount_point)? {
            let options = mount_options(&fs, writable)?;
            run_linux(
                distro,
                &["mount", "-t", &fs, "-o", options, &device, &mount_point],
            )?;
        }
        Ok((
            mount_path(distro, disk.number, partition.number),
            is_writable(distro, &mount_point)?,
        ))
    })();
    let error = match result {
        Ok(path) => return Ok(path),
        Err(error) => error,
    };
    if !attached_by_us {
        return Err(error);
    }
    let can_detach = lsblk(distro)
        .ok()
        .and_then(|devices| {
            find_disk(&devices, disk.size)
                .ok()
                .flatten()
                .map(|node| !has_mounts(node))
        })
        .unwrap_or(false);
    if !can_detach {
        return Err(format!(
            "{error} The disk may remain attached to WSL; it was not detached because its state could not be verified or another partition is mounted."
        ));
    }
    if let Err(cleanup_error) =
        crate::winhelper::perform(lucis_rover_storage::helper::HelperRequest {
            version: lucis_rover_storage::helper::HELPER_PROTOCOL_VERSION,
            action: lucis_rover_storage::helper::HelperAction::DetachLinuxDisk {
                disk_number: disk.number,
            },
        })
    {
        return Err(format!(
            "{error} The disk remains attached to WSL because cleanup failed: {cleanup_error}"
        ));
    }
    Err(error)
}

pub fn unmount_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
) -> Result<String, String> {
    validate_distro(distro)?;
    verify_wsl2(distro)?;
    let (device, _) = linux_partition(distro, disk, partition)?;
    let mount_point = mount_point(disk.number, partition.number);
    let mounted = run_linux_optional(
        distro,
        &[
            "findmnt",
            "-rn",
            "--mountpoint",
            &mount_point,
            "-o",
            "SOURCE",
        ],
    )?;
    if mounted.status.success() {
        let source = decode_output(&mounted.stdout).trim().to_owned();
        if source != device {
            return Err(format!(
                "The WSL mount path is occupied by {source}, not the selected partition {device}."
            ));
        }
        run_linux(distro, &["umount", &mount_point])?;
    } else if mounted.status.code() != Some(1) {
        return Err(format!(
            "Couldn't inspect the Linux mount point {mount_point}: {}",
            process_message(&mounted)
        ));
    }

    let nodes = lsblk(distro)?;
    let root = find_disk(&nodes, disk.size)?
        .ok_or_else(|| "The disk disappeared from WSL after unmounting.".to_owned())?;
    if has_mounts(root) {
        return Ok("Partition unmounted; the disk remains attached because another partition is mounted in WSL.".into());
    }
    crate::winhelper::perform(lucis_rover_storage::helper::HelperRequest {
        version: lucis_rover_storage::helper::HELPER_PROTOCOL_VERSION,
        action: lucis_rover_storage::helper::HelperAction::DetachLinuxDisk {
            disk_number: disk.number,
        },
    })?;
    Ok("Linux partition unmounted and disk detached from WSL.".into())
}

/// Switches a mounted partition between read-only and read-write (unmount, then mount again
/// with the other options; on failure the old mode is restored). Returns the new mode.
pub fn remount_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    writable: bool,
) -> Result<(PathBuf, bool), String> {
    validate_distro(distro)?;
    verify_wsl2(distro)?;
    let (device, fs) = linux_partition(distro, disk, partition)?;
    let mount_point = mount_point(disk.number, partition.number);
    if !ensure_mountpoint_available(distro, &device, &mount_point)? {
        return Err("The partition isn't mounted any more; mount it again.".to_owned());
    }
    let was = is_writable(distro, &mount_point)?;
    let path = mount_path(distro, disk.number, partition.number);
    if was == writable {
        return Ok((path, was));
    }
    run_linux(distro, &["umount", &mount_point])?;
    let mount = |w: bool| {
        run_linux(
            distro,
            &[
                "mount",
                "-t",
                &fs,
                "-o",
                mount_options(&fs, w)?,
                &device,
                &mount_point,
            ],
        )
    };
    if let Err(error) = mount(writable) {
        return match mount(was) {
            Ok(_) => Err(error),
            Err(again) => Err(format!(
                "{error} Mounting it again as before also failed ({again}); mount it from Storage."
            )),
        };
    }
    Ok((path, is_writable(distro, &mount_point)?))
}

/// Whether the mount at `mount_point` accepts writes.
fn is_writable(distro: &str, mount_point: &str) -> Result<bool, String> {
    let options = run_linux(
        distro,
        &[
            "findmnt",
            "-rn",
            "--mountpoint",
            mount_point,
            "-o",
            "OPTIONS",
        ],
    )?;
    Ok(is_rw_options(options.trim()))
}

fn is_rw_options(options: &str) -> bool {
    options.split(',').next() == Some("rw")
}

fn verify_wsl2(distro: &str) -> Result<(), String> {
    let release = run_linux(distro, &["uname", "-r"])?;
    if is_wsl2_kernel(&release) {
        Ok(())
    } else {
        Err(format!(
            "The selected distribution is not running a verifiable WSL 2 kernel ({}).",
            release.trim()
        ))
    }
}

fn is_wsl2_kernel(release: &str) -> bool {
    let release = release.trim().to_ascii_lowercase();
    release.contains("microsoft-standard") || release.contains("wsl2")
}

fn linux_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
) -> Result<(String, String), String> {
    let devices = lsblk(distro)?;
    let root = find_disk(&devices, disk.size)?.ok_or_else(|| {
        "The selected physical disk isn't attached to this WSL distribution.".to_owned()
    })?;
    let part = find_partition(root, partition.number, partition.length)?;
    let fs = part
        .fstype
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    mount_options(&fs, false)?;
    let device = format!("/dev/{}", safe_device_name(&part.name)?);
    Ok((device, fs))
}

fn find_partition(disk: &BlockDevice, number: u32, size: u64) -> Result<&BlockDevice, String> {
    let mut matches = disk
        .children
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|child| {
            child.kind == "part" && child.partn == Some(number) && child.size == Some(size)
        });
    let Some(partition) = matches.next() else {
        return Err(format!(
            "WSL couldn't match Windows partition {number} by number and exact size."
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "WSL reported multiple matches for Windows partition {number}; refusing an ambiguous match."
        ));
    }
    Ok(partition)
}

fn linux_disk(distro: &str, disk_size: u64) -> Result<Option<String>, String> {
    let devices = lsblk(distro)?;
    find_disk(&devices, disk_size)?
        .map(|device| safe_device_name(&device.name).map(|name| format!("/dev/{name}")))
        .transpose()
}

fn find_disk(devices: &[BlockDevice], disk_size: u64) -> Result<Option<&BlockDevice>, String> {
    let mut matches = devices
        .iter()
        .filter(|device| device.kind == "disk" && device.size == Some(disk_size));
    let Some(device) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(
            "More than one WSL disk has the expected size; refusing an ambiguous match.".into(),
        );
    }
    Ok(Some(device))
}

fn has_mounts(device: &BlockDevice) -> bool {
    device.mountpoints.as_ref().is_some_and(|points| {
        points
            .iter()
            .any(|point| point.as_deref().is_some_and(|p| !p.is_empty()))
    }) || device
        .children
        .as_ref()
        .is_some_and(|children| children.iter().any(has_mounts))
}

fn lsblk(distro: &str) -> Result<Vec<BlockDevice>, String> {
    let output = run_linux(
        distro,
        &[
            "lsblk",
            "--json",
            "--bytes",
            "--output",
            "NAME,TYPE,SIZE,PARTN,FSTYPE,MOUNTPOINTS",
        ],
    )?;
    #[derive(Deserialize)]
    struct Output {
        blockdevices: Vec<BlockDevice>,
    }
    serde_json::from_str::<Output>(&output)
        .map(|result| result.blockdevices)
        .map_err(|e| format!("WSL returned invalid block-device data: {e}"))
}

fn ensure_mountpoint_available(distro: &str, device: &str, path: &str) -> Result<bool, String> {
    let output = run_linux_optional(
        distro,
        &["findmnt", "-rn", "--mountpoint", path, "-o", "SOURCE"],
    )?;
    if output.status.success() {
        let source = decode_output(&output.stdout).trim().to_owned();
        if source == device {
            return Ok(true);
        }
        return Err(format!(
            "The WSL mount path is already used by {source}; refusing to replace it."
        ));
    } else if output.status.code() != Some(1) {
        return Err(format!(
            "Couldn't inspect the WSL mount path {path}: {}",
            process_message(&output)
        ));
    }
    run_linux(distro, &["mkdir", "-p", path])?;
    Ok(false)
}

fn run_linux(distro: &str, args: &[&str]) -> Result<String, String> {
    let output = run_linux_optional(distro, args)?;
    if output.status.success() {
        Ok(decode_output(&output.stdout))
    } else {
        Err(format!(
            "WSL command '{}' failed: {}",
            args.first().copied().unwrap_or(""),
            process_message(&output)
        ))
    }
}

fn run_linux_optional(distro: &str, args: &[&str]) -> Result<Output, String> {
    let output = Command::new("wsl.exe")
        .args(["--distribution", distro, "--user", "root", "--exec"])
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Couldn't start WSL command: {e}"))?;
    Ok(output)
}

fn process_message(output: &Output) -> String {
    let stderr = decode_output(&output.stderr);
    let text = if stderr.trim().is_empty() {
        decode_output(&output.stdout)
    } else {
        stderr
    };
    if text.trim().is_empty() {
        format!("process exited with {}", output.status)
    } else {
        text.trim().to_owned()
    }
}

pub(crate) fn decode_output(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
    if bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).all(|byte| *byte == 0) {
        String::from_utf16_lossy(
            &bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect::<Vec<_>>(),
        )
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Read-only mounts also skip journal replay so nothing at all is written. Read-write mounts
/// replay the journal like Linux would.
fn mount_options(fs: &str, writable: bool) -> Result<&'static str, String> {
    match fs {
        "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" if writable => Ok("rw,noatime"),
        "ext2" => Ok("ro"),
        "ext3" | "ext4" => Ok("ro,noload"),
        "btrfs" => Ok("ro,nologreplay"),
        "xfs" | "f2fs" => Ok("ro,norecovery"),
        _ => Err(format!(
            "WSL detected unsupported or unknown Linux filesystem '{fs}'. Only ext2/3/4, Btrfs, XFS, and F2FS are enabled."
        )),
    }
}

fn mount_point(disk: u32, partition: u32) -> String {
    format!("/mnt/lucis-rover/physicaldrive{disk}-part{partition}")
}

pub fn mount_path(distro: &str, disk: u32, partition: u32) -> PathBuf {
    let path = mount_point(disk, partition);
    PathBuf::from(format!(
        r"\\wsl.localhost\{distro}{}",
        path.replace('/', "\\")
    ))
}

fn validate_distro(distro: &str) -> Result<(), String> {
    if distro.is_empty()
        || matches!(distro, "." | "..")
        || distro.trim() != distro
        || distro
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '/' | '\0'))
    {
        Err("The selected WSL distribution name is invalid.".into())
    } else {
        Ok(())
    }
}

fn internal_distribution(name: &str) -> bool {
    name.eq_ignore_ascii_case("docker-desktop") || name.eq_ignore_ascii_case("docker-desktop-data")
}

fn safe_device_name(name: &str) -> Result<&str, String> {
    if !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        Ok(name)
    } else {
        Err("WSL returned an invalid Linux device name.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf16_wsl_list_output_and_filters_internal_distros() {
        let bytes: Vec<u8> = "\u{feff}Ubuntu\r\nDocker-Desktop\r\nFedora\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse_distributions(&bytes), ["Fedora", "Ubuntu"]);
    }

    #[test]
    fn parses_lsblk_and_requires_exact_disk_and_partition_match() {
        let data = r#"{"blockdevices":[{"name":"sdc","type":"disk","size":1000,"children":[{"name":"sdc1","type":"part","size":900,"partn":1,"fstype":"ext4","mountpoints":[null]}]}]}"#;
        #[derive(Deserialize)]
        struct TestOutput {
            blockdevices: Vec<BlockDevice>,
        }
        let devices = serde_json::from_str::<TestOutput>(data)
            .unwrap()
            .blockdevices;
        let disk = find_disk(&devices, 1000).unwrap().unwrap();
        let part = find_partition(disk, 1, 900).unwrap();
        assert_eq!(safe_device_name(&part.name), Ok("sdc1"));
        assert!(find_partition(disk, 1, 901).is_err());
        assert!(find_disk(&devices, 999).unwrap().is_none());
        let mut ambiguous = devices.clone();
        ambiguous.push(devices[0].clone());
        assert!(find_disk(&ambiguous, 1000).is_err());
        assert_eq!(mount_options("ext4", false), Ok("ro,noload"));
        assert_eq!(mount_options("btrfs", false), Ok("ro,nologreplay"));
        assert_eq!(mount_options("xfs", false), Ok("ro,norecovery"));
        assert_eq!(mount_options("f2fs", false), Ok("ro,norecovery"));
        assert_eq!(mount_options("ext4", true), Ok("rw,noatime"));
        assert!(mount_options("crypto_LUKS", false).is_err());
        assert!(mount_options("crypto_LUKS", true).is_err());
        assert!(is_rw_options("rw,noatime,errors=remount-ro"));
        assert!(!is_rw_options("ro,noload"));
    }

    #[test]
    fn linux_mount_paths_are_generated_from_numeric_ids_only() {
        assert_eq!(mount_point(3, 2), "/mnt/lucis-rover/physicaldrive3-part2");
        assert!(is_wsl2_kernel("5.15.167.4-microsoft-standard-WSL2"));
        assert!(!is_wsl2_kernel("4.4.0-22621-Microsoft"));
        assert!(safe_device_name("nvme0n1p2").is_ok());
        assert!(safe_device_name("../../etc/passwd").is_err());
        assert!(validate_distro("../Ubuntu").is_err());
        assert!(validate_distro(r"..\Ubuntu").is_err());
    }
}
