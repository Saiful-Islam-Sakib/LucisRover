//! Linux partition access through WSL 2: read-only by default, read-write when asked.

use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::AtomicBool,
    time::Duration,
};

use lucis_rover_storage::{Disk, Partition};
use serde::Deserialize;

use crate::platform::{
    process::{MAX_OUTPUT, RunError, capture_bytes},
    system_info::{SystemTool, system_tool},
};

mod mounts;
pub(crate) use mounts::MountOutcome;

const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// The first command of a mount change may have to boot WSL and the distribution, which took
/// about 30 seconds on a cold virtual machine, so it gets longer than an ordinary read.
const START_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const EDIT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Deserialize)]
struct BlockDevice {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    size: Option<u64>,
    serial: Option<String>,
    start: Option<u64>,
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
    let mut command = Command::new(system_tool(SystemTool::Wsl)?);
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
) -> MountOutcome<(PathBuf, bool)> {
    mounts::mount(distro, disk, partition, writable, &mut mounts::Native)
}

pub fn unmount_partition(distro: &str, disk: &Disk, partition: &Partition) -> MountOutcome<String> {
    mounts::unmount(distro, disk, partition, &mut mounts::Native)
}

/// Switches a mounted partition between read-only and read-write (unmount, then mount again
/// with the other options). Uncertain execution is never automatically rolled back.
pub fn remount_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    writable: bool,
) -> MountOutcome<(PathBuf, bool)> {
    mounts::remount(distro, disk, partition, writable, &mut mounts::Native)
}

pub fn check_partition(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
) -> MountOutcome<Option<bool>> {
    mounts::check(distro, disk, partition, &mut mounts::Native)
}

fn is_rw_options(options: &str) -> bool {
    options.split(',').next() == Some("rw")
}

fn is_wsl2_kernel(release: &str) -> bool {
    let release = release.trim().to_ascii_lowercase();
    release.contains("microsoft-standard") || release.contains("wsl2")
}

fn find_partition(
    disk: &BlockDevice,
    number: u32,
    offset: u64,
    size: u64,
) -> Result<&BlockDevice, String> {
    let mut matches = disk
        .children
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|child| {
            child.kind == "part"
                && child.partn == Some(number)
                && child.start.and_then(|start| start.checked_mul(512)) == Some(offset)
                && child.size == Some(size)
        });
    let Some(partition) = matches.next() else {
        return Err(format!(
            "WSL couldn't match Windows partition {number} by exact offset, number and size."
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "WSL reported multiple matches for Windows partition {number}; refusing an ambiguous match."
        ));
    }
    Ok(partition)
}

fn find_disk<'a>(
    devices: &'a [BlockDevice],
    disk_size: u64,
    expected_serial: &str,
) -> Result<Option<&'a BlockDevice>, String> {
    let expected_serial = expected_serial.trim();
    if expected_serial.is_empty() {
        return Err(
            "Windows didn't report a stable disk serial, so WSL cannot verify the attached disk."
                .into(),
        );
    }
    let mut matches = devices.iter().filter(|device| {
        device.kind == "disk"
            && device.size == Some(disk_size)
            && device
                .serial
                .as_deref()
                .is_some_and(|serial| serial.trim().eq_ignore_ascii_case(expected_serial))
    });
    let Some(device) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(
            "More than one WSL disk has the expected serial and size; refusing an ambiguous match."
                .into(),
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
    crate::platform::process::decode_windows_text(bytes)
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

pub(crate) fn internal_distribution(name: &str) -> bool {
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
    /// Device number (stat %d); with inode and ile_type it identifies the reviewed object.
    pub dev: u64,
    /// File-type bits of the raw mode (S_IFMT, e.g.  o120000 for a symbolic link).
    pub file_type: u32,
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

/// What `copy_linux_modes` needs: the distributions holding the sources and the copies (the same
/// one, or two different ones) and each copy's Linux path paired with its source's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxModeCopy {
    pub source_distro: String,
    pub target_distro: String,
    pub pairs: Vec<(String, String)>,
}

impl LinuxModeCopy {
    fn one_distribution(&self) -> bool {
        self.source_distro.eq_ignore_ascii_case(&self.target_distro)
    }
}

/// Copies made through Windows' WSL file sharing get default Linux permissions. When every source
/// is in one distribution and every copied top-level item is in one distribution (the same or
/// another), pairs each copy with its source so the permissions can be copied afterwards: by name,
/// or for a renamed copy ("x - Copy.sh", "x - Copy (2).sh", "x (2).sh") by the name it came from.
/// Windows files have no Linux permissions, so copies to or from Windows are left out.
pub fn linux_copy_pairs(sources: &[PathBuf], results: &[PathBuf]) -> Option<LinuxModeCopy> {
    fn locate(path: &std::path::Path) -> Option<(&str, (String, String))> {
        path.to_str()?;
        Some((path.file_name()?.to_str()?, linux_location(path)?))
    }
    let sources = sources
        .iter()
        .map(|p| locate(p))
        .collect::<Option<Vec<_>>>()?;
    let results = results
        .iter()
        .map(|p| locate(p))
        .collect::<Option<Vec<_>>>()?;
    let source_distro = sources.first()?.1.0.clone();
    let target_distro = results.first()?.1.0.clone();
    let spread = |items: &[(&str, (String, String))], distro: &str| {
        items
            .iter()
            .any(|(_, (d, _))| !d.eq_ignore_ascii_case(distro))
    };
    if spread(&sources, &source_distro) || spread(&results, &target_distro) {
        return None;
    }
    let same = source_distro.eq_ignore_ascii_case(&target_distro);
    let pairs: Vec<_> = results
        .iter()
        .filter_map(|(name, (_, copy))| {
            let source = |wanted: &str| sources.iter().find(|(n, _)| *n == wanted);
            let (_, (_, source)) = source(name)
                .or_else(|| copy_origins(name).iter().find_map(|origin| source(origin)))?;
            (!same || source != copy).then(|| (source.clone(), copy.clone()))
        })
        .collect();
    (!pairs.is_empty()).then_some(LinuxModeCopy {
        source_distro,
        target_distro,
        pairs,
    })
}

/// The names a renamed copy may have come from: `ops::names::unique_path` adds " - Copy",
/// " - Copy (n)" or " (n)" before a file's extension, or at the end of a folder's name.
fn copy_origins(name: &str) -> Vec<String> {
    fn strip(stem: &str) -> Option<&str> {
        if let Some(base) = stem.strip_suffix(" - Copy") {
            return Some(base);
        }
        let open = stem.strip_suffix(')')?.rfind(" (")?;
        let number = &stem[open + 2..stem.len() - 1];
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let base = &stem[..open];
        Some(base.strip_suffix(" - Copy").unwrap_or(base))
    }
    let mut origins: Vec<String> = strip(name).map(str::to_owned).into_iter().collect();
    if let Some(dot) = name.rfind('.').filter(|&dot| dot > 0)
        && let Some(base) = strip(&name[..dot])
    {
        origins.push(format!("{base}{}", &name[dot..]));
    }
    origins.retain(|origin| !origin.is_empty());
    origins
}

/// For each source/copy pair: the copy (and, for a folder, everything in it that came from the
/// source) takes the source's permission bits. Symbolic links are skipped, because chmod would
/// follow them. Runs as the distribution's default user, who owns the new copies.
const MODE_SCRIPT: &str = r#"fail=0
while [ "$#" -ge 2 ]; do
  s=$1; d=$2; shift 2
  if [ -L "$s" ] || [ -L "$d" ]; then continue; fi
  if [ -d "$s" ]; then
    (cd -- "$s" && D=$d find . ! -type l -exec sh -c 'for p do chmod --reference="$p" -- "$D/$p" || exit 1; done' sh {} +) || fail=1
  else
    chmod --reference="$s" -- "$d" || fail=1
  fi
done
exit $fail"#;

/// Keeps each command line well under Windows' 32,767-character limit.
const MODE_ARGS_BUDGET: usize = 16_000;

pub fn copy_linux_modes(copy: &LinuxModeCopy, stop: &AtomicBool) -> Result<(), String> {
    copy_linux_modes_with(copy, stop, capture_bytes)
}

type Runner<'a> =
    dyn FnMut(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError> + 'a;

fn copy_linux_modes_with(
    copy: &LinuxModeCopy,
    stop: &AtomicBool,
    mut run: impl FnMut(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Result<(), String> {
    validate_distro(&copy.source_distro)?;
    validate_distro(&copy.target_distro)?;
    if copy
        .pairs
        .iter()
        .flat_map(|(s, d)| [s, d])
        .any(|p| !p.starts_with('/') || p.contains('\0'))
    {
        return Err("A Linux path for copying permissions isn't absolute.".into());
    }
    if copy.one_distribution() {
        run_mode_script(
            &copy.target_distro,
            MODE_SCRIPT,
            &copy.pairs,
            stop,
            &mut run,
        )
    } else {
        let modes = read_linux_modes(copy, stop, &mut run)?;
        run_mode_script(&copy.target_distro, APPLY_SCRIPT, &modes, stop, &mut run)
    }
}

/// Runs `script` with the pairs as arguments, in chunks, as the distribution's default user.
fn run_mode_script(
    distro: &str,
    script: &str,
    pairs: &[(String, String)],
    stop: &AtomicBool,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    for chunk in mode_chunks(pairs) {
        let mut args = vec!["sh", "-c", script, "sh"];
        for (first, second) in chunk {
            args.push(first);
            args.push(second);
        }
        let mut command = property_command(distro, false, &args)?;
        let output = run(&mut command, EDIT_TIMEOUT, Some(stop), MAX_OUTPUT)
            .map_err(|error| format!("Couldn't copy Linux permissions: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "Some Linux permissions weren't copied: {}",
                process_message(&output)
            ));
        }
    }
    Ok(())
}

/// Between distributions: lists each source's permission bits (folders recursively, symbolic
/// links skipped) as NUL-terminated "<pair index> <octal mode> <relative path>" records.
const READ_MODES_SCRIPT: &str = r#"fail=0
while [ "$#" -ge 2 ]; do
  i=$1; s=$2; shift 2
  if [ -L "$s" ]; then continue; fi
  if [ -d "$s" ]; then
    (cd -- "$s" && find . ! -type l -printf "$i %m %P\0") || fail=1
  else
    m=$(stat -c %a -- "$s") && printf '%s %s \0' "$i" "$m" || fail=1
  fi
done
exit $fail"#;

/// Sets each "<octal mode> <path>" pair, skipping symbolic links and entries that weren't copied.
const APPLY_SCRIPT: &str = r#"fail=0
while [ "$#" -ge 2 ]; do
  m=$1; d=$2; shift 2
  if [ -L "$d" ] || [ ! -e "$d" ]; then continue; fi
  chmod -- "$m" "$d" || fail=1
done
exit $fail"#;

/// Reads the sources' modes in their distribution and maps them onto the copies' paths.
fn read_linux_modes(
    copy: &LinuxModeCopy,
    stop: &AtomicBool,
    run: &mut Runner<'_>,
) -> Result<Vec<(String, String)>, String> {
    let indexed: Vec<(String, String)> = copy
        .pairs
        .iter()
        .enumerate()
        .map(|(i, (source, _))| (i.to_string(), source.clone()))
        .collect();
    let mut modes = Vec::new();
    for chunk in mode_chunks(&indexed) {
        let mut args = vec!["sh", "-c", READ_MODES_SCRIPT, "sh"];
        for (index, source) in chunk {
            args.push(index);
            args.push(source);
        }
        let mut command = property_command(&copy.source_distro, false, &args)?;
        let output = run(&mut command, EDIT_TIMEOUT, Some(stop), MAX_OUTPUT)
            .map_err(|error| format!("Couldn't read Linux permissions: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "Some Linux permissions couldn't be read: {}",
                process_message(&output)
            ));
        }
        modes.extend(parse_mode_records(&output.stdout, &copy.pairs)?);
    }
    Ok(modes)
}

fn parse_mode_records(
    stdout: &[u8],
    pairs: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    let unexpected = || "Unexpected output while reading Linux permissions.".to_string();
    stdout
        .split(|&b| b == 0)
        .filter(|record| !record.is_empty())
        .map(|record| {
            let record = std::str::from_utf8(record).map_err(|_| unexpected())?;
            let mut parts = record.splitn(3, ' ');
            let (index, mode, relative) = (parts.next(), parts.next(), parts.next());
            let (_, copy) = index
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| pairs.get(i))
                .ok_or_else(unexpected)?;
            let mode = mode
                .filter(|m| {
                    (1..=4).contains(&m.len()) && m.bytes().all(|b| (b'0'..=b'7').contains(&b))
                })
                .ok_or_else(unexpected)?;
            let relative = relative.ok_or_else(unexpected)?;
            let path = match relative {
                "" => copy.clone(),
                relative => format!("{}/{relative}", copy.trim_end_matches('/')),
            };
            Ok((mode.to_owned(), path))
        })
        .collect()
}

fn mode_chunks(pairs: &[(String, String)]) -> Vec<&[(String, String)]> {
    let (mut chunks, mut start, mut size) = (Vec::new(), 0, 0);
    for (i, (source, copy)) in pairs.iter().enumerate() {
        let len = source.len() + copy.len() + 8;
        if i > start && size + len > MODE_ARGS_BUDGET {
            chunks.push(&pairs[start..i]);
            (start, size) = (i, 0);
        }
        size += len;
    }
    if start < pairs.len() {
        chunks.push(&pairs[start..]);
    }
    chunks
}

const META_SCRIPT: &str = r#"stat -c '%f|%F|%u|%U|%g|%G|%i|%h|%d' -- "$1" || exit 1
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
    let mut command = property_command(distro, true, &["sh", "-c", META_SCRIPT, "sh", path])?;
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

fn property_command(distro: &str, as_root: bool, args: &[&str]) -> Result<Command, String> {
    let mut command = Command::new(system_tool(SystemTool::Wsl)?);
    command.args(["--distribution", distro]);
    if as_root {
        command.args(["--user", "root"]);
    }
    command.arg("--exec").args(args);
    Ok(command)
}

fn parse_meta(out: &str) -> Option<LinuxMeta> {
    let mut lines = out.lines();
    let f: Vec<&str> = lines.next()?.split('|').collect();
    if f.len() != 9 {
        return None;
    }
    let raw = u32::from_str_radix(f[0], 16).ok()?;
    let mut m = LinuxMeta {
        mode: raw & 0o7777,
        file_type: raw & 0o170000,
        dev: f[8].parse().ok()?,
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

const SYMLINK: u32 = 0o120000;

/// One shell process checks that the path still names the reviewed object (device, inode and
/// file type) immediately before each change and reports each completed step on stdout.
/// Exit 90 means the item no longer matches; 91/92 mean chmod/chown failed.
const EDIT_SCRIPT: &str = r#"p=$1 dev=$2 ino=$3 type=$4 mode=$5 owner=$6 rec=$7
check() {
  cur=$(stat -c '%d %i %f' -- "$p") || { echo 'the reviewed Linux item no longer exists; it was not changed' >&2; exit 90; }
  set -- $cur
  [ "$1" = "$dev" ] && [ "$2" = "$ino" ] && [ $(( 0x$3 & 61440 )) -eq "$type" ] || { echo 'the path now names a different Linux item; it was not changed' >&2; exit 90; }
}
r=; [ "$rec" = 1 ] && r=-R
check
if [ -n "$mode" ]; then chmod $r "$mode" -- "$p" || exit 91; echo lucis-step-chmod; check; fi
if [ -n "$owner" ]; then chown -h $r ${r:+-P} -- "$owner" "$p" || exit 92; echo lucis-step-chown; fi
exit 0"#;

/// Changes permissions and/or owner of the reviewed Linux item, as the default user or root.
///
/// The edit is bound to `reviewed`'s device, inode and type: a replaced or retargeted path
/// is refused. The check and each change run in one Linux shell, but coreutils has no
/// handle-based chmod/chown, so a Linux process could still swap the path in between.
/// Symbolic links keep their own owner (`chown -h`, `-P` when recursive) and refuse
/// permission changes, which Linux would apply to the link's target. Recursive changes
/// follow the folder's contents at the time they run; those children were not reviewed.
pub fn set_linux_meta(
    distro: &str,
    path: &str,
    reviewed: &LinuxMeta,
    mode: Option<u32>,
    owner: Option<(&str, &str)>,
    recursive: bool,
    as_root: bool,
) -> Result<(), String> {
    set_linux_meta_with(
        distro,
        path,
        reviewed,
        mode,
        owner,
        recursive,
        as_root,
        capture_bytes,
    )
}

#[allow(clippy::too_many_arguments)]
fn set_linux_meta_with(
    distro: &str,
    path: &str,
    reviewed: &LinuxMeta,
    mode: Option<u32>,
    owner: Option<(&str, &str)>,
    recursive: bool,
    as_root: bool,
    run: impl FnOnce(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Result<(), String> {
    validate_property_target(distro, path)?;
    if let Some((user, group)) = owner
        && (!valid_account(user) || !valid_account(group))
    {
        return Err("Owner and group must be Linux names or numbers.".to_owned());
    }
    if mode.is_some() && reviewed.file_type == SYMLINK {
        return Err(
            "Linux applies permission changes to a symbolic link's target, not the link; open the target to change its permissions. No command was started."
                .to_owned(),
        );
    }
    let (dev, ino, kind) = (
        reviewed.dev.to_string(),
        reviewed.inode.to_string(),
        reviewed.file_type.to_string(),
    );
    let mode = mode
        .map(|mode| format!("{:o}", mode & 0o7777))
        .unwrap_or_default();
    let owner = owner
        .map(|(user, group)| format!("{user}:{group}"))
        .unwrap_or_default();
    let mut command = property_command(
        distro,
        as_root,
        &[
            "sh",
            "-c",
            EDIT_SCRIPT,
            "sh",
            path,
            &dev,
            &ino,
            &kind,
            &mode,
            &owner,
            if recursive { "1" } else { "0" },
        ],
    )?;
    let output = run(&mut command, EDIT_TIMEOUT, None, MAX_OUTPUT).map_err(|error| {
        if matches!(&error, RunError::Start { .. }) {
            format!("WSL couldn't start the permission change: {error} No permission or owner command was started.")
        } else {
            format!(
                "WSL permission change couldn't complete: {error} Changes may have been partly applied. A Linux command may still be running after its Windows client stops; inspect it before retrying."
            )
        }
    })?;
    if output.status.success() {
        return Ok(());
    }
    let steps = decode_output(&output.stdout);
    let earlier = if steps.contains("lucis-step-") {
        " An earlier metadata command completed."
    } else {
        ""
    };
    let (what, consequence) = match output.status.code() {
        Some(90) if earlier.is_empty() => (
            "change was refused",
            "\nRefresh Properties to review the current item.",
        ),
        Some(90) => (
            "change stopped",
            "\nThe item changed after the permission step; refresh and inspect it before retrying.",
        ),
        Some(91) => (
            "chmod failed",
            "\nChanges may have been partly applied; refresh and inspect the file or folder before retrying.",
        ),
        Some(92) => (
            "chown failed",
            "\nChanges may have been partly applied; refresh and inspect the file or folder before retrying.",
        ),
        _ => (
            "permission change failed",
            "\nChanges may have been partly applied; refresh and inspect the file or folder before retrying.",
        ),
    };
    Err(format!(
        "WSL {what}: {}{earlier}{consequence}",
        process_message(&output)
    ))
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
            assert_eq!(command.get_program(), system_tool(SystemTool::Wsl).unwrap());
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
            assert_eq!(cmd.get_program(), system_tool(SystemTool::Wsl).unwrap());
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
                    "41ed|directory|1000|me|1000|me|1234|3|2049\n--fs\next4\n--link\n--xattr\nuser.note=\"\u{6c49}\"\n",
                ),
                Vec::new(),
            ))
        })
        .unwrap();
        assert_eq!(metadata.mode, 0o755);
        assert_eq!((metadata.dev, metadata.file_type), (2049, 0o040000));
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

    fn reviewed(file_type: u32) -> LinuxMeta {
        LinuxMeta {
            dev: 2049,
            inode: 1234,
            file_type,
            ..Default::default()
        }
    }

    #[test]
    fn invalid_owner_is_rejected_before_any_command_starts() {
        let error = set_linux_meta_with(
            "Ubuntu",
            "/owned",
            &reviewed(0o040000),
            Some(0o755),
            Some(("me", "-invalid")),
            true,
            false,
            |_, _, _, _| panic!("Invalid owner was validated only after starting WSL"),
        )
        .unwrap_err();
        assert!(error.contains("Owner and group"));
    }

    #[test]
    fn permission_edits_are_bound_to_the_reviewed_linux_object_in_one_script() {
        let path = "/owned/a b;$(not-a-command)";
        set_linux_meta_with(
            "Ubuntu",
            path,
            &reviewed(0o040000),
            Some(0o755),
            Some(("me", "1000")),
            true,
            false,
            |cmd, timeout, cancel, limit| {
                assert!(cancel.is_none());
                assert_eq!((timeout, limit), (EDIT_TIMEOUT, MAX_OUTPUT));
                let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
                assert_eq!(
                    args,
                    [
                        "--distribution",
                        "Ubuntu",
                        "--exec",
                        "sh",
                        "-c",
                        EDIT_SCRIPT,
                        "sh",
                        path,
                        "2049",
                        "1234",
                        "16384",
                        "755",
                        "me:1000",
                        "1"
                    ]
                );
                Ok(reply(
                    0,
                    b"lucis-step-chmod\nlucis-step-chown\n".to_vec(),
                    Vec::new(),
                ))
            },
        )
        .unwrap();

        let refused = set_linux_meta_with(
            "Ubuntu",
            path,
            &reviewed(0o100000),
            None,
            Some(("1000", "2000")),
            false,
            true,
            |cmd, _, _, _| {
                let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
                assert_eq!(
                    &args[..5],
                    ["--distribution", "Ubuntu", "--user", "root", "--exec"]
                );
                assert_eq!(&args[13..], ["", "1000:2000", "0"]);
                Ok(reply(
                    90,
                    Vec::new(),
                    utf16("the path now names a different Linux item; it was not changed"),
                ))
            },
        )
        .unwrap_err();
        assert!(refused.contains("refused") && refused.contains("different Linux item"));
        assert!(!refused.contains("earlier metadata command completed"));

        let partial = set_linux_meta_with(
            "Ubuntu",
            path,
            &reviewed(0o100000),
            Some(0o600),
            Some(("me", "me")),
            false,
            false,
            |_, _, _, _| {
                Ok(reply(
                    92,
                    b"lucis-step-chmod\n".to_vec(),
                    utf16("permission denied: \u{6c49}"),
                ))
            },
        )
        .unwrap_err();
        assert!(
            partial.contains("chown failed") && partial.contains("permission denied: \u{6c49}")
        );
        assert!(partial.contains("earlier metadata command completed"));
        assert!(partial.contains("partly applied"));

        let unknown = set_linux_meta_with(
            "Ubuntu",
            path,
            &reviewed(0o100000),
            Some(0o600),
            None,
            false,
            false,
            |_, _, _, _| Err(RunError::TimedOut),
        )
        .unwrap_err();
        assert!(unknown.contains("still be running") && unknown.contains("before retrying"));
    }

    #[test]
    fn symbolic_links_keep_their_own_owner_and_never_retarget_permissions() {
        let error = set_linux_meta_with(
            "Ubuntu",
            "/owned/link",
            &reviewed(SYMLINK),
            Some(0o600),
            None,
            false,
            false,
            |_, _, _, _| panic!("a symbolic-link permission change must not start"),
        )
        .unwrap_err();
        assert!(error.contains("target") && error.contains("No command was started"));
        set_linux_meta_with(
            "Ubuntu",
            "/owned/link",
            &reviewed(SYMLINK),
            None,
            Some(("me", "me")),
            true,
            false,
            |_, _, _, _| Ok(reply(0, b"lucis-step-chown\n".to_vec(), Vec::new())),
        )
        .unwrap();
        assert!(EDIT_SCRIPT.contains("chown -h $r ${r:+-P}"));
    }
    #[test]
    fn parses_lsblk_and_requires_exact_disk_and_partition_match() {
        let data = r#"{"blockdevices":[{"name":"sdc","type":"disk","size":1000,"serial":"fake-serial","children":[{"name":"sdc1","type":"part","size":900,"start":0,"partn":1,"fstype":"ext4","mountpoints":[null]}]}]}"#;
        #[derive(Deserialize)]
        struct TestOutput {
            blockdevices: Vec<BlockDevice>,
        }
        let devices = serde_json::from_str::<TestOutput>(data)
            .unwrap()
            .blockdevices;
        let disk = find_disk(&devices, 1000, "fake-serial").unwrap().unwrap();
        let part = find_partition(disk, 1, 0, 900).unwrap();
        assert_eq!(safe_device_name(&part.name), Ok("sdc1"));
        assert!(find_partition(disk, 1, 512, 900).is_err());
        assert!(find_partition(disk, 1, 0, 901).is_err());
        assert!(find_disk(&devices, 999, "fake-serial").unwrap().is_none());
        assert!(find_disk(&devices, 1000, "other-serial").unwrap().is_none());
        assert!(find_disk(&devices, 1000, "").is_err());
        let mut ambiguous = devices.clone();
        ambiguous.push(devices[0].clone());
        assert!(find_disk(&ambiguous, 1000, "fake-serial").is_err());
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

    fn one_copy(pairs: Vec<(String, String)>) -> LinuxModeCopy {
        LinuxModeCopy {
            source_distro: "Ubuntu".into(),
            target_distro: "Ubuntu".into(),
            pairs,
        }
    }

    #[test]
    fn linux_copies_pair_with_their_sources_by_name_or_the_name_they_came_from() {
        let wsl = |p: &str| PathBuf::from(format!(r"\\wsl.localhost\Ubuntu\{p}"));
        let copy = linux_copy_pairs(
            &[wsl(r"home\me\a.sh"), wsl(r"home\me\dir")],
            &[
                wsl(r"tmp\a.sh"),
                wsl(r"tmp\dir"),
                wsl(r"home\me\a - Copy.sh"),
                wsl(r"home\me\dir - Copy (2)"),
                wsl(r"tmp\a (3).sh"),
                wsl(r"tmp\unrelated.txt"),
            ],
        )
        .unwrap();
        assert_eq!(
            (copy.source_distro.as_str(), copy.target_distro.as_str()),
            ("Ubuntu", "Ubuntu")
        );
        let pair = |s: &str, d: &str| (s.to_owned(), d.to_owned());
        assert_eq!(
            copy.pairs,
            [
                pair("/home/me/a.sh", "/tmp/a.sh"),
                pair("/home/me/dir", "/tmp/dir"),
                pair("/home/me/a.sh", "/home/me/a - Copy.sh"),
                pair("/home/me/dir", "/home/me/dir - Copy (2)"),
                pair("/home/me/a.sh", "/tmp/a (3).sh"),
            ]
        );

        let other = PathBuf::from(r"\\wsl$\Debian\tmp\a.sh");
        let across =
            linux_copy_pairs(&[wsl(r"home\me\a.sh")], std::slice::from_ref(&other)).unwrap();
        assert_eq!(
            (across.source_distro.as_str(), across.target_distro.as_str()),
            ("Ubuntu", "Debian")
        );
        assert_eq!(across.pairs, [pair("/home/me/a.sh", "/tmp/a.sh")]);
        assert_eq!(
            linux_copy_pairs(&[wsl(r"home\me\a.sh")], &[wsl(r"tmp\a.sh"), other]),
            None,
            "copies spread over two distributions are left alone"
        );

        let windows = PathBuf::from(r"C:\Users\me\a.sh");
        assert_eq!(
            linux_copy_pairs(std::slice::from_ref(&windows), &[wsl(r"tmp\a.sh")]),
            None
        );
        assert_eq!(linux_copy_pairs(&[wsl(r"home\me\a.sh")], &[windows]), None);
        assert_eq!(
            linux_copy_pairs(&[wsl(r"home\me\a.sh")], &[wsl(r"home\me\a.sh")]),
            None,
            "an item isn't paired with itself"
        );
    }

    #[test]
    fn copy_names_lead_back_to_their_origin() {
        assert_eq!(copy_origins("a - Copy.sh"), ["a.sh"]);
        assert_eq!(copy_origins("dir - Copy"), ["dir"]);
        assert_eq!(copy_origins("dir - Copy (12)"), ["dir"]);
        // `unique_path` splits at the last dot, as `Path::file_stem` does.
        assert_eq!(copy_origins("report.tar (2).gz"), ["report.tar.gz"]);
        assert_eq!(copy_origins("my.dir - Copy"), ["my.dir"]);
        assert!(copy_origins("plain.txt").is_empty());
        assert!(copy_origins("x (beta).txt").is_empty());
        assert!(copy_origins(" - Copy").is_empty());
    }

    #[test]
    fn linux_permissions_are_copied_by_the_default_user_in_bounded_chunks() {
        let stop = AtomicBool::new(false);
        let pairs = vec![("/home/me/a".to_owned(), "/tmp/a".to_owned())];
        let mut calls = 0;
        copy_linux_modes_with(
            &one_copy(pairs.clone()),
            &stop,
            |command, timeout, cancel, limit| {
                calls += 1;
                let args: Vec<_> = command
                    .get_args()
                    .map(|arg| arg.to_str().unwrap())
                    .collect();
                assert_eq!(
                    args,
                    [
                        "--distribution",
                        "Ubuntu",
                        "--exec",
                        "sh",
                        "-c",
                        MODE_SCRIPT,
                        "sh",
                        "/home/me/a",
                        "/tmp/a"
                    ]
                );
                assert_eq!((timeout, limit), (EDIT_TIMEOUT, MAX_OUTPUT));
                assert!(std::ptr::eq(cancel.unwrap(), &stop));
                Ok(reply(0, Vec::new(), Vec::new()))
            },
        )
        .unwrap();
        assert_eq!(calls, 1);

        let error = copy_linux_modes_with(&one_copy(pairs), &stop, |_, _, _, _| {
            Ok(reply(
                1,
                Vec::new(),
                b"chmod: Operation not permitted".to_vec(),
            ))
        })
        .unwrap_err();
        assert!(error.contains("weren't copied") && error.contains("not permitted"));

        let relative = vec![("home/me/a".to_owned(), "/tmp/a".to_owned())];
        assert!(
            copy_linux_modes_with(
                &one_copy(relative),
                &stop,
                |_, _, _, _| -> Result<Output, RunError> {
                    panic!("no command may start for a relative path")
                }
            )
            .is_err()
        );

        let long = "/".to_owned() + &"x".repeat(5_000);
        let many: Vec<_> = (0..5).map(|_| (long.clone(), long.clone())).collect();
        let chunks = mode_chunks(&many);
        assert!(chunks.len() > 1 && chunks.iter().map(|c| c.len()).sum::<usize>() == 5);
        assert!(
            chunks.iter().all(
                |c| c.iter().map(|(s, d)| s.len() + d.len()).sum::<usize>() <= MODE_ARGS_BUDGET
            )
        );
    }

    #[test]
    fn between_distributions_modes_are_read_from_the_source_and_set_on_the_copy() {
        let stop = AtomicBool::new(false);
        let copy = LinuxModeCopy {
            source_distro: "Ubuntu".into(),
            target_distro: "Debian".into(),
            pairs: vec![
                ("/home/me/key".into(), "/srv/key".into()),
                ("/home/me/dir".into(), "/srv/dir/".into()),
            ],
        };
        let mut seen = Vec::new();
        copy_linux_modes_with(&copy, &stop, |command, _, _, _| {
            let args: Vec<String> = command
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect();
            let distro = args[1].clone();
            let script = args[5].clone();
            seen.push((distro.clone(), args[7..].to_vec()));
            if distro == "Ubuntu" {
                assert_eq!(script, READ_MODES_SCRIPT);
                Ok(reply(
                    0,
                    b"0 600 \x001 700 \x001 640 notes/a b.txt\x00".to_vec(),
                    Vec::new(),
                ))
            } else {
                assert_eq!(script, APPLY_SCRIPT);
                Ok(reply(0, Vec::new(), Vec::new()))
            }
        })
        .unwrap();
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            seen,
            [
                (
                    "Ubuntu".into(),
                    strings(&["0", "/home/me/key", "1", "/home/me/dir"])
                ),
                (
                    "Debian".into(),
                    strings(&[
                        "600",
                        "/srv/key",
                        "700",
                        "/srv/dir/",
                        "640",
                        "/srv/dir/notes/a b.txt"
                    ])
                ),
            ]
        );

        let error = copy_linux_modes_with(&copy, &stop, |_, _, _, _| {
            Ok(reply(0, b"7 600 \x00".to_vec(), Vec::new()))
        })
        .unwrap_err();
        assert!(
            error.contains("Unexpected output"),
            "an unknown pair index is refused"
        );
        let error = copy_linux_modes_with(&copy, &stop, |_, _, _, _| {
            Ok(reply(0, b"0 6x0 \x00".to_vec(), Vec::new()))
        })
        .unwrap_err();
        assert!(error.contains("Unexpected output"), "a mode must be octal");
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
        let out = "41ed|directory|1000|me|1000|me|1234|3|2049\n--fs\next2/ext3\n--link\n--xattr\n# file: /x\nuser.note=\"hi\"\n";
        let m = parse_meta(out).unwrap();
        assert_eq!(
            (m.mode, m.kind.as_str(), m.uid, m.links),
            (0o755, "directory", 1000, 3)
        );
        assert_eq!(m.fs, "ext2/ext3");
        assert_eq!(m.target, None);
        assert_eq!(m.xattrs, vec![("user.note".to_owned(), "hi".to_owned())]);
        let link = parse_meta(
            "a1ff|symbolic link|0|root|0|root|9|1|38\n--fs\nbtrfs\n--link\n../t\n--xattr\n",
        )
        .unwrap();
        assert_eq!(link.target.as_deref(), Some("../t"));
        assert_eq!((link.dev, link.inode, link.file_type), (38, 9, SYMLINK));
        assert!(parse_meta("41ed|directory|1000|me|1000|me|1234|3").is_none());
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
