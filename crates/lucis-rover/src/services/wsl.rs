//! Linux partition access through WSL 2: read-only by default, read-write when asked.

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use lucis_rover_storage::{Disk, Partition};
use serde::Deserialize;

use crate::platform::process::{CREATE_NO_WINDOW, MAX_OUTPUT, RunError, capture_bytes};

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const EDIT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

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

pub fn distributions(stop: &AtomicBool) -> Result<Vec<String>, String> {
    distributions_with(stop, capture_bytes)
}

fn distributions_with(
    stop: &AtomicBool,
    run: impl FnOnce(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Result<Vec<String>, String> {
    let mut command = Command::new("wsl.exe");
    command.args(["--list", "--quiet"]);
    let output = run(&mut command, READ_TIMEOUT, Some(stop), MAX_OUTPUT)
        .map_err(|error| format!("Couldn't query WSL distributions: {error}"))?;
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
    let bom = bytes.strip_prefix(&[0xFF, 0xFE]);
    let bytes = bom.unwrap_or(bytes);
    if bom.is_some()
        || bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).any(|byte| *byte == 0)
    {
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

/// Linux metadata for one path inside a WSL distribution (also our mounted partitions).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LinuxMeta {
    /// Permission bits including setuid/setgid/sticky (`0o7777`).
    pub mode: u32,
    pub kind: String,
    pub uid: u32,
    pub user: String,
    pub gid: u32,
    pub group: String,
    pub inode: u64,
    pub links: u64,
    pub fs: String,
    pub target: Option<String>,
    pub xattrs: Vec<(String, String)>,
}

/// `\\wsl.localhost\Ubuntu\home\me` → ("Ubuntu", "/home/me"). Also accepts `\\wsl$\`.
pub fn linux_location(path: &std::path::Path) -> Option<(String, String)> {
    let s = path.to_string_lossy();
    let lower = s.to_ascii_lowercase();
    let rest = [
        r"\\wsl.localhost\",
        r"\\wsl$\",
        r"\\?\unc\wsl.localhost\",
        r"\\?\unc\wsl$\",
    ]
    .iter()
    .find(|p| lower.starts_with(*p))
    .map(|p| &s[p.len()..])?;
    let (distro, tail) = rest.split_once('\\').unwrap_or((rest, ""));
    if distro.is_empty() {
        return None;
    }
    Some((
        distro.to_owned(),
        format!("/{}", tail.trim_end_matches('\\').replace('\\', "/")),
    ))
}

const META_SCRIPT: &str = r#"stat -c '%f|%F|%u|%U|%g|%G|%i|%h' -- "$1" || exit 1
echo '--fs'; stat -f -c %T -- "$1"
echo '--link'; [ -L "$1" ] && readlink -- "$1"
echo '--xattr'; command -v getfattr >/dev/null 2>&1 && getfattr --absolute-names -d -m - -- "$1" 2>/dev/null
true"#;

pub fn linux_meta(distro: &str, path: &str, stop: &AtomicBool) -> Result<LinuxMeta, String> {
    linux_meta_with(distro, path, stop, capture_bytes)
}

fn linux_meta_with(
    distro: &str,
    path: &str,
    stop: &AtomicBool,
    run: impl FnOnce(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Result<LinuxMeta, String> {
    validate_property_target(distro, path)?;
    let mut command = property_command(distro, true, &["sh", "-c", META_SCRIPT, "sh", path]);
    let output = run(&mut command, READ_TIMEOUT, Some(stop), MAX_OUTPUT)
        .map_err(|error| format!("Couldn't read Linux metadata: {error}"))?;
    if !output.status.success() {
        return Err(format!("WSL stat failed: {}", process_message(&output)));
    }
    let text = decode_output(&output.stdout);
    parse_meta(&text).ok_or_else(|| format!("Unexpected output from stat: {}", text.trim()))
}

fn validate_property_target(distro: &str, path: &str) -> Result<(), String> {
    validate_distro(distro)?;
    if path.is_empty() || path.contains('\0') {
        return Err("The Linux metadata path is empty or contains a NUL character.".into());
    }
    Ok(())
}

fn property_command(distro: &str, as_root: bool, args: &[&str]) -> Command {
    let mut command = Command::new("wsl.exe");
    command.args(["--distribution", distro]);
    if as_root {
        command.args(["--user", "root"]);
    }
    command.arg("--exec").args(args);
    command
}

fn parse_meta(out: &str) -> Option<LinuxMeta> {
    let mut lines = out.lines();
    let f: Vec<&str> = lines.next()?.split('|').collect();
    if f.len() != 8 {
        return None;
    }
    let mut m = LinuxMeta {
        mode: u32::from_str_radix(f[0], 16).ok()? & 0o7777,
        kind: f[1].to_owned(),
        uid: f[2].parse().ok()?,
        user: f[3].to_owned(),
        gid: f[4].parse().ok()?,
        group: f[5].to_owned(),
        inode: f[6].parse().ok()?,
        links: f[7].parse().ok()?,
        ..Default::default()
    };
    let mut section = "";
    for line in lines {
        match line {
            "--fs" | "--link" | "--xattr" => section = line,
            "" => {}
            _ => match section {
                "--fs" => m.fs = line.to_owned(),
                "--link" => m.target = Some(line.to_owned()),
                "--xattr" if !line.starts_with('#') => {
                    let (k, v) = line.split_once('=').unwrap_or((line, ""));
                    m.xattrs
                        .push((k.to_owned(), v.trim_matches('"').to_owned()));
                }
                _ => {}
            },
        }
    }
    Some(m)
}

/// `rwxr-xr-x` (with s/S/t/T for the special bits), as `ls -l` shows it.
pub fn mode_text(mode: u32) -> String {
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    let exec =
        |x: u32, special: u32, on: char, off: char| match (mode & x != 0, mode & special != 0) {
            (true, true) => on,
            (false, true) => off,
            (true, false) => 'x',
            (false, false) => '-',
        };
    [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        exec(0o100, 0o4000, 's', 'S'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        exec(0o010, 0o2000, 's', 'S'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        exec(0o001, 0o1000, 't', 'T'),
    ]
    .iter()
    .collect()
}

/// A user or group as `chown` accepts it: a Linux name or a number.
pub fn valid_account(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && (name.chars().all(|c| c.is_ascii_digit())
            || (name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
                && name.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.')
                })))
}

/// Runs `chmod` and/or `chown` on a Linux path, as the distribution's default user or as root.
pub fn set_linux_meta(
    distro: &str,
    path: &str,
    mode: Option<u32>,
    owner: Option<(&str, &str)>,
    recursive: bool,
    as_root: bool,
) -> Result<(), String> {
    set_linux_meta_with(distro, path, mode, owner, recursive, as_root, capture_bytes)
}

fn set_linux_meta_with(
    distro: &str,
    path: &str,
    mode: Option<u32>,
    owner: Option<(&str, &str)>,
    recursive: bool,
    as_root: bool,
    mut run: impl FnMut(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Result<(), String> {
    validate_property_target(distro, path)?;
    if let Some((user, group)) = owner
        && (!valid_account(user) || !valid_account(group))
    {
        return Err("Owner and group must be Linux names or numbers.".to_owned());
    }
    let started = Instant::now();
    let mut completed = false;
    let mut execute = |args: &[&str]| -> Result<(), String> {
        let earlier = if completed {
            " An earlier metadata command completed."
        } else {
            ""
        };
        let mut command = property_command(distro, as_root, args);
        let output = run(
            &mut command,
            EDIT_TIMEOUT.saturating_sub(started.elapsed()),
            None,
            MAX_OUTPUT,
        )
        .map_err(|error| {
            let uncertainty = if matches!(&error, RunError::Start { .. }) && !completed {
                " No permission or owner command was started."
            } else {
                " Changes may have been partly applied. A Linux command may still be running \
                 after its Windows client stops; inspect it before retrying."
            };
            format!(
                "WSL {} couldn't complete: {error}{earlier}{uncertainty}",
                args[0]
            )
        })?;
        if !output.status.success() {
            return Err(format!(
                "WSL {} failed: {}{earlier}\nChanges may have been partly applied; refresh \
                 and inspect the file or folder before retrying.",
                args[0],
                process_message(&output)
            ));
        }
        completed = true;
        Ok(())
    };
    let r = if recursive { Some("-R") } else { None };
    if let Some(mode) = mode {
        let m = format!("{:o}", mode & 0o7777);
        let args: Vec<&str> = ["chmod"]
            .into_iter()
            .chain(r)
            .chain([m.as_str(), "--", path])
            .collect();
        execute(&args)?;
    }
    if let Some((user, group)) = owner {
        let spec = format!("{user}:{group}");
        let args: Vec<&str> = ["chown"]
            .into_iter()
            .chain(r)
            .chain([spec.as_str(), "--", path])
            .collect();
        execute(&args)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::windows::process::ExitStatusExt, sync::atomic::Ordering};

    fn reply(code: u32, stdout: Vec<u8>, stderr: Vec<u8>) -> Output {
        Output {
            status: std::process::ExitStatus::from_raw(code),
            stdout,
            stderr,
        }
    }

    fn utf16(text: &str) -> Vec<u8> {
        std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[test]
    fn decodes_utf16_wsl_list_output_and_filters_internal_distros() {
        let bytes: Vec<u8> = "\u{feff}Ubuntu\r\nDocker-Desktop\r\nFedora\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse_distributions(&bytes), ["Fedora", "Ubuntu"]);
    }

    #[test]
    fn decodes_non_ascii_utf16_wsl_output_without_corrupting_utf8() {
        let text = "\u{00e9}\u{6c49}\u{1f4c1}\r\n";
        for bom in [false, true] {
            let bytes: Vec<_> = bom
                .then_some(0xfeff)
                .into_iter()
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(decode_output(&bytes), text);
        }
        assert_eq!(decode_output(text.as_bytes()), text);
    }

    #[test]
    fn distribution_discovery_preserves_unicode_and_uses_bounded_cancellable_capture() {
        let stop = AtomicBool::new(false);
        let names = distributions_with(&stop, |command, timeout, cancel, limit| {
            assert_eq!(command.get_program(), "wsl.exe");
            let args: Vec<_> = command
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect();
            assert_eq!(args, ["--list", "--quiet"]);
            assert_eq!(timeout, READ_TIMEOUT);
            assert_eq!(limit, MAX_OUTPUT);
            assert!(std::ptr::eq(cancel.unwrap(), &stop));
            Ok(reply(
                0,
                utf16("* Ubuntu\r\nDocker-Desktop\r\nFedora-\u{6c49}\u{1f4c1}\r\nubuntu\r\n"),
                Vec::new(),
            ))
        })
        .unwrap();
        assert_eq!(names, ["Fedora-\u{6c49}\u{1f4c1}", "Ubuntu"]);
    }

    #[test]
    fn distribution_discovery_reports_cancel_timeout_output_and_exit_failures() {
        let stop = AtomicBool::new(true);
        let error = distributions_with(&stop, |_, _, cancel, _| {
            assert!(cancel.unwrap().load(Ordering::Relaxed));
            Err(RunError::Cancelled)
        })
        .unwrap_err();
        assert!(error.contains("Couldn't query WSL distributions") && error.contains("Cancelled"));
        stop.store(false, Ordering::Relaxed);
        for (error, message) in [
            (RunError::TimedOut, "too long"),
            (RunError::OutputLimit { limit: 17 }, "17-byte limit"),
        ] {
            let error = distributions_with(&stop, |_, _, _, _| Err(error)).unwrap_err();
            assert!(error.contains(message));
        }
        let error = distributions_with(&stop, |_, _, _, _| {
            Ok(reply(1, Vec::new(), utf16("WSL refused: \u{6c49}")))
        })
        .unwrap_err();
        assert!(error.contains("WSL isn't available: WSL refused: \u{6c49}"));
        let error = distributions_with(&stop, |_, _, _, _| Ok(reply(1, Vec::new(), Vec::new())))
            .unwrap_err();
        assert!(error.contains("process exited with"));
    }

    #[test]
    fn property_reads_forward_native_output_identity_and_cancellation_to_bounded_capture() {
        let stop = AtomicBool::new(false);
        let path = "/owned/a b;$(not-a-command)";
        let metadata = linux_meta_with("Ubuntu", path, &stop, |cmd, timeout, cancel, limit| {
            assert_eq!(cmd.get_program(), "wsl.exe");
            let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
            assert_eq!(
                args,
                [
                    "--distribution",
                    "Ubuntu",
                    "--user",
                    "root",
                    "--exec",
                    "sh",
                    "-c",
                    META_SCRIPT,
                    "sh",
                    path
                ]
            );
            assert!(std::ptr::eq(cancel.unwrap(), &stop));
            assert_eq!(timeout, READ_TIMEOUT);
            assert_eq!(limit, MAX_OUTPUT);
            Ok(reply(
                0,
                utf16(
                    "41ed|directory|1000|me|1000|me|1234|3\n--fs\next4\n--link\n--xattr\nuser.note=\"\u{6c49}\"\n",
                ),
                Vec::new(),
            ))
        })
        .unwrap();
        assert_eq!(metadata.mode, 0o755);
        assert_eq!(
            metadata.xattrs,
            [("user.note".to_owned(), "\u{6c49}".to_owned())]
        );
        stop.store(true, Ordering::Relaxed);
        let error = linux_meta_with("Ubuntu", path, &stop, |_, _, cancel, _| {
            assert!(cancel.unwrap().load(Ordering::Relaxed));
            Err(RunError::Cancelled)
        })
        .unwrap_err();
        assert!(error.contains("Cancelled"));
        stop.store(false, Ordering::Relaxed);
        let error = linux_meta_with("Ubuntu", path, &stop, |_, _, _, _| Err(RunError::TimedOut))
            .unwrap_err();
        assert!(error.contains("too long"));
    }

    #[test]
    fn invalid_owner_is_rejected_before_an_earlier_chmod_can_run() {
        let error = set_linux_meta_with(
            "Ubuntu",
            "/owned",
            Some(0o755),
            Some(("me", "-invalid")),
            true,
            false,
            |_, _, _, _| panic!("Invalid owner was validated only after applying chmod"),
        )
        .unwrap_err();
        assert!(error.contains("Owner and group"));
    }

    #[test]
    fn permission_commands_share_a_deadline_and_report_partial_or_unknown_effects() {
        let mut calls = Vec::new();
        let path = "/owned/a b;$(not-a-command)";
        let error = set_linux_meta_with(
            "Ubuntu",
            path,
            Some(0o755),
            Some(("me", "1000")),
            true,
            false,
            |cmd, timeout, cancel, limit| {
                assert!(cancel.is_none());
                assert!(timeout > Duration::ZERO && timeout <= EDIT_TIMEOUT);
                assert_eq!(limit, MAX_OUTPUT);
                calls.push((
                    cmd.get_args()
                        .map(|arg| arg.to_str().unwrap().to_owned())
                        .collect::<Vec<_>>(),
                    timeout,
                ));
                if calls.len() == 1 {
                    std::thread::sleep(Duration::from_millis(2));
                    Ok(reply(0, Vec::new(), Vec::new()))
                } else {
                    Ok(reply(1, Vec::new(), utf16("permission denied: \u{6c49}")))
                }
            },
        )
        .unwrap_err();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0].0,
            [
                "--distribution",
                "Ubuntu",
                "--exec",
                "chmod",
                "-R",
                "755",
                "--",
                path
            ]
        );
        assert_eq!(
            calls[1].0,
            [
                "--distribution",
                "Ubuntu",
                "--exec",
                "chown",
                "-R",
                "me:1000",
                "--",
                path
            ]
        );
        assert!(calls[1].1 < calls[0].1);
        assert!(error.contains("permission denied: \u{6c49}"));
        assert!(error.contains("earlier metadata command completed"));
        assert!(error.contains("partly applied"));

        let error = set_linux_meta_with(
            "Ubuntu",
            path,
            None,
            Some(("1000", "2000")),
            false,
            true,
            |cmd, _, _, _| {
                let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
                assert_eq!(
                    args,
                    [
                        "--distribution",
                        "Ubuntu",
                        "--user",
                        "root",
                        "--exec",
                        "chown",
                        "1000:2000",
                        "--",
                        path
                    ]
                );
                Err(RunError::TimedOut)
            },
        )
        .unwrap_err();
        assert!(error.contains("still be running") && error.contains("before retrying"));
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

    #[test]
    fn reads_linux_locations_and_metadata() {
        use std::path::Path;
        assert_eq!(
            linux_location(Path::new(r"\\wsl.localhost\Ubuntu\home\me\a b.txt")),
            Some(("Ubuntu".to_owned(), "/home/me/a b.txt".to_owned()))
        );
        assert_eq!(
            linux_location(Path::new(r"\\WSL$\Debian")),
            Some(("Debian".to_owned(), "/".to_owned()))
        );
        assert_eq!(linux_location(Path::new(r"C:\Users")), None);
        let out = "41ed|directory|1000|me|1000|me|1234|3\n--fs\next2/ext3\n--link\n--xattr\n# file: /x\nuser.note=\"hi\"\n";
        let m = parse_meta(out).unwrap();
        assert_eq!(
            (m.mode, m.kind.as_str(), m.uid, m.links),
            (0o755, "directory", 1000, 3)
        );
        assert_eq!(m.fs, "ext2/ext3");
        assert_eq!(m.target, None);
        assert_eq!(m.xattrs, vec![("user.note".to_owned(), "hi".to_owned())]);
        let link = parse_meta(
            "a1ff|symbolic link|0|root|0|root|9|1\n--fs\nbtrfs\n--link\n../t\n--xattr\n",
        )
        .unwrap();
        assert_eq!(link.target.as_deref(), Some("../t"));
        assert_eq!(mode_text(0o755), "rwxr-xr-x");
        assert_eq!(mode_text(0o4755), "rwsr-xr-x");
        assert_eq!(mode_text(0o1777), "rwxrwxrwt");
        assert_eq!(mode_text(0o2640), "rw-r-S---");
        assert!(valid_account("www-data") && valid_account("1000") && valid_account("_apt"));
        assert!(
            !valid_account("Root")
                && !valid_account("a:b")
                && !valid_account("-r")
                && !valid_account("")
        );
    }
}
