//! Format, create, delete and resize partitions and initialize blank disks, via the Windows
//! Storage cmdlets. Every value reaches PowerShell through environment variables (never spliced
//! into the script), and the script re-checks the disk and partition against what the app saw.

use std::process::Command;

use lucis_rover_storage::helper::{DiskRef, FsChoice, HelperAction, PartRef, label_problem};

const MIB: u64 = 1 << 20;

/// Checks the disk is the one the app listed and isn't the one Windows runs from.
const DISK_CHECK: &str = r#"
$ErrorActionPreference = 'Stop'
$d = Get-Disk -Number ([uint32]$env:LR_DISK)
if ($d.Size -ne [uint64]$env:LR_DISK_SIZE) { throw 'The disk changed since the list was read. Rescan and try again.' }
$w = @(Get-CimInstance -ClassName Win32_DiskDrive | Where-Object { $_.Index -eq $d.Number })
if ($w.Count -ne 1 -or -not $env:LR_DEVICE_ID -or $w[0].PNPDeviceID -ine $env:LR_DEVICE_ID) { throw 'The physical disk identity changed since the list was read. Rescan and try again.' }
if ($d.IsBoot -or $d.IsSystem) { throw 'This disk holds Windows and is protected.' }
if ($d.IsReadOnly) { throw 'The disk is read-only.' }
"#;

/// Checks the partition still sits where the app saw it and isn't a system partition.
const PART_CHECK: &str = r#"
$p = Get-Partition -DiskNumber $d.Number -PartitionNumber ([uint32]$env:LR_PART)
if ($p.Offset -ne [uint64]$env:LR_OFFSET -or $p.Size -ne [uint64]$env:LR_LENGTH) { throw 'The partition changed since the list was read. Rescan and try again.' }
if ($p.IsBoot -or $p.IsSystem -or ($p.Type -in @('System', 'Reserved', 'Recovery'))) { throw 'This is a system partition and is protected.' }
"#;

const FORMAT: &str = r#"
Format-Volume -Partition $p -FileSystem $env:LR_FS -NewFileSystemLabel $env:LR_LABEL -Full:($env:LR_QUICK -ne '1') -Force -Confirm:$false | Out-Null
"#;

const CREATE: &str = r#"
$n = New-Partition -DiskNumber $d.Number -Offset ([uint64]$env:LR_OFFSET) -Size ([uint64]$env:LR_SIZE) -AssignDriveLetter
Format-Volume -Partition $n -FileSystem $env:LR_FS -NewFileSystemLabel $env:LR_LABEL -Force -Confirm:$false | Out-Null
"#;

const DELETE: &str = r#"
Remove-Partition -DiskNumber $d.Number -PartitionNumber $p.PartitionNumber -Confirm:$false
"#;

const RESIZE: &str = r#"
$s = Get-PartitionSupportedSize -DiskNumber $d.Number -PartitionNumber $p.PartitionNumber
$want = [uint64]$env:LR_NEW
if ($want -lt $s.SizeMin) { throw ('Windows can shrink this partition to ' + [math]::Ceiling($s.SizeMin / 1MB) + ' MB at the least.') }
if ($want -gt $s.SizeMax) { throw ('This partition can grow to ' + [math]::Floor($s.SizeMax / 1MB) + ' MB at the most.') }
Resize-Partition -DiskNumber $d.Number -PartitionNumber $p.PartitionNumber -Size $want -Confirm:$false
"#;

const INITIALIZE: &str = r#"
if ($d.PartitionStyle -ne 'RAW') { throw 'The disk is already initialized.' }
Initialize-Disk -Number $d.Number -PartitionStyle GPT -Confirm:$false
"#;

/// A PowerShell script, its environment and the message shown when it succeeds.
type Plan = (String, Vec<(&'static str, String)>, String);

/// What to run for `action`.
fn plan(action: &HelperAction) -> Result<Plan, String> {
    let disk_env = |d: &DiskRef| -> Result<Vec<(&'static str, String)>, String> {
        if d.device_id.trim().is_empty() {
            return Err(
                "The physical disk identity is unavailable. Rescan before changing storage.".into(),
            );
        }
        Ok(vec![
            ("LR_DISK", d.number.to_string()),
            ("LR_DISK_SIZE", d.size.to_string()),
            ("LR_DEVICE_ID", d.device_id.clone()),
        ])
    };
    let part_env = |p: &PartRef| -> Result<Vec<(&'static str, String)>, String> {
        let mut env = disk_env(&p.disk)?;
        env.push(("LR_PART", p.number.to_string()));
        env.push(("LR_OFFSET", p.offset.to_string()));
        env.push(("LR_LENGTH", p.length.to_string()));
        Ok(env)
    };
    let check_label = |fs: FsChoice, label: &str| match label_problem(fs, label) {
        Some(p) => Err(p),
        None => Ok(()),
    };
    Ok(match action {
        HelperAction::FormatPartition {
            part,
            fs,
            label,
            quick,
        } => {
            check_label(*fs, label)?;
            if fs.max_size().is_some_and(|max| part.length > max) {
                return Err("Windows formats FAT32 only up to 32 GB. Choose exFAT or NTFS.".into());
            }
            let mut env = part_env(part)?;
            env.push(("LR_FS", fs.name().into()));
            env.push(("LR_LABEL", label.clone()));
            env.push(("LR_QUICK", if *quick { "1" } else { "0" }.into()));
            (
                format!("{DISK_CHECK}{PART_CHECK}{FORMAT}"),
                env,
                format!("Formatted as {}.", fs.name()),
            )
        }
        HelperAction::CreatePartition {
            disk,
            offset,
            size,
            fs,
            label,
        } => {
            check_label(*fs, label)?;
            if *size < 16 * MIB {
                return Err("A new partition needs at least 16 MB.".into());
            }
            if fs.max_size().is_some_and(|max| *size > max) {
                return Err("Windows formats FAT32 only up to 32 GB. Choose exFAT or NTFS.".into());
            }
            let mut env = disk_env(disk)?;
            env.push(("LR_OFFSET", offset.to_string()));
            env.push(("LR_SIZE", size.to_string()));
            env.push(("LR_FS", fs.name().into()));
            env.push(("LR_LABEL", label.clone()));
            (
                format!("{DISK_CHECK}{CREATE}"),
                env,
                format!("Created a {} partition.", fs.name()),
            )
        }
        HelperAction::DeletePartition { part } => (
            format!("{DISK_CHECK}{PART_CHECK}{DELETE}"),
            part_env(part)?,
            "Partition deleted.".into(),
        ),
        HelperAction::ResizePartition { part, new_length } => {
            let mut env = part_env(part)?;
            env.push(("LR_NEW", new_length.to_string()));
            (
                format!("{DISK_CHECK}{PART_CHECK}{RESIZE}"),
                env,
                "Partition resized.".into(),
            )
        }
        HelperAction::InitializeDisk { disk } => (
            format!("{DISK_CHECK}{INITIALIZE}"),
            disk_env(disk)?,
            "Disk initialized (GPT).".into(),
        ),
        _ => return Err("Not a disk-management request.".into()),
    })
}

fn disk_of(action: &HelperAction) -> Option<u32> {
    match action {
        HelperAction::FormatPartition { part, .. }
        | HelperAction::DeletePartition { part }
        | HelperAction::ResizePartition { part, .. } => Some(part.disk.number),
        HelperAction::CreatePartition { disk, .. } | HelperAction::InitializeDisk { disk } => {
            Some(disk.number)
        }
        _ => None,
    }
}

pub fn run(action: &HelperAction) -> Result<String, String> {
    let (script, env, done) = plan(action)?;
    // Belt and braces: the script refuses boot/system disks too.
    if let Some(n) = disk_of(action)
        && super::windows_system_disks()?.contains(&n)
    {
        return Err("This disk holds Windows and is protected.".into());
    }
    let mut command = Command::new(lucis_rover_platform::system_info::system_tool(
        lucis_rover_platform::system_info::SystemTool::PowerShell,
    )?);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .envs(env);
    let captured = super::run_mutating_command(&mut command)?;
    if captured.output.status.success() {
        Ok(if captured.truncated {
            format!("{done} {}", super::TRUNCATED_OUTPUT)
        } else {
            done
        })
    } else {
        // PowerShell follows the message with "At line:… char:…" details.
        let message = super::process_message(&captured.output.stderr, &captured.output.stdout);
        let first = message
            .split_once('\n')
            .map_or(message.as_str(), |(first, _)| first)
            .trim();
        Err(if captured.truncated {
            format!("{first} {}", super::TRUNCATED_OUTPUT)
        } else {
            first.to_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part() -> PartRef {
        PartRef {
            disk: DiskRef {
                number: 3,
                size: 1 << 40,
                device_id: r"SCSI\DISK&VEN_TEST".into(),
            },
            number: 2,
            offset: MIB,
            length: 64 << 30,
        }
    }

    #[test]
    fn values_travel_in_the_environment_not_the_script() {
        let action = HelperAction::FormatPartition {
            part: part(),
            fs: FsChoice::Ntfs,
            label: "x'; Remove-Item C:\\ -Recurse; '".into(),
            quick: true,
        };
        // A label with forbidden characters never reaches PowerShell at all.
        assert!(plan(&action).is_err());
        let action = HelperAction::FormatPartition {
            part: part(),
            fs: FsChoice::Ntfs,
            label: "Backup".into(),
            quick: true,
        };
        let (script, env, _) = plan(&action).unwrap();
        assert!(!script.contains("Backup"));
        assert!(script.contains("$env:LR_LABEL"));
        assert!(env.contains(&("LR_LABEL", "Backup".into())));
        assert!(env.contains(&("LR_OFFSET", MIB.to_string())));
        assert!(env.contains(&("LR_DISK_SIZE", (1u64 << 40).to_string())));
        assert!(env.contains(&("LR_DEVICE_ID", r"SCSI\DISK&VEN_TEST".into())));
        assert!(script.contains("$w[0].PNPDeviceID -ine $env:LR_DEVICE_ID"));
    }

    #[test]
    fn fat32_and_tiny_partitions_are_refused() {
        let big_fat = HelperAction::FormatPartition {
            part: part(),
            fs: FsChoice::Fat32,
            label: String::new(),
            quick: true,
        };
        assert!(plan(&big_fat).unwrap_err().contains("32 GB"));
        let tiny = HelperAction::CreatePartition {
            disk: part().disk,
            offset: MIB,
            size: MIB,
            fs: FsChoice::Ntfs,
            label: String::new(),
        };
        assert!(plan(&tiny).is_err());
        assert!(
            plan(&HelperAction::ReadDriveHealth {
                disk: DiskRef {
                    number: 0,
                    size: 0,
                    device_id: String::new(),
                },
            })
            .is_err()
        );
    }

    #[test]
    fn disk_management_refuses_targets_without_a_pnp_identity() {
        let mut target = part();
        target.disk.device_id.clear();
        let action = HelperAction::DeletePartition { part: target };
        assert!(
            plan(&action)
                .unwrap_err()
                .contains("physical disk identity is unavailable")
        );
    }
}
