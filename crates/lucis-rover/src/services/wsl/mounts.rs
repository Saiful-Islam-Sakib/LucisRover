use super::*;
use crate::platform::process::{MutationOutput, capture_mutation_within};
use lucis_rover_storage::helper::{DiskRef, HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest};

#[derive(Debug)]
pub(crate) struct MountOutcome<T> {
    pub(crate) result: Result<T, String>,
    pub(crate) notices: Vec<String>,
    pub(crate) errors: Vec<String>,
    pub(crate) uncertain: bool,
}

pub(super) trait Bridge {
    /// Runs `uname -r`, starting WSL and the distribution first if they are stopped.
    fn start(&mut self, distro: &str) -> Result<Output, RunError>;
    fn read(&mut self, distro: &str, args: &[&str]) -> Result<Output, RunError>;
    fn mutate(&mut self, distro: &str, args: &[&str]) -> Result<MutationOutput, RunError>;
    fn helper(&mut self, action: HelperAction) -> crate::winhelper::Completion<String>;
    fn verify_disk(&mut self, disk: &DiskRef, prevent_windows_mount: bool) -> Result<(), String>;
}

pub(super) struct Native;

impl Bridge for Native {
    fn start(&mut self, distro: &str) -> Result<Output, RunError> {
        capture_bytes(
            &mut native_command(distro, &["uname", "-r"])?,
            START_TIMEOUT,
            None,
            MAX_OUTPUT,
        )
    }

    fn read(&mut self, distro: &str, args: &[&str]) -> Result<Output, RunError> {
        capture_bytes(
            &mut native_command(distro, args)?,
            READ_TIMEOUT,
            None,
            MAX_OUTPUT,
        )
    }

    fn mutate(&mut self, distro: &str, args: &[&str]) -> Result<MutationOutput, RunError> {
        // A hung WSL (a disk unplugged while mounted) must not block Storage and closing forever.
        capture_mutation_within(&mut native_command(distro, args)?, MAX_OUTPUT, EDIT_TIMEOUT)
    }

    fn helper(&mut self, action: HelperAction) -> crate::winhelper::Completion<String> {
        crate::winhelper::perform_detailed(HelperRequest {
            version: HELPER_PROTOCOL_VERSION,
            action,
        })
    }

    fn verify_disk(&mut self, disk: &DiskRef, prevent_windows_mount: bool) -> Result<(), String> {
        if prevent_windows_mount {
            crate::winstorage::validate_linux_disk(disk.number, disk.size, &disk.device_id)
        } else {
            crate::winstorage::validate_disk_identity(disk.number, disk.size, &disk.device_id)
        }
    }
}

/// The root WSL command for a mount step. If Windows' own `wsl.exe` can't be located, nothing
/// is started and the step reports a start failure.
fn native_command(distro: &str, args: &[&str]) -> Result<Command, RunError> {
    property_command(distro, true, args).map_err(|message| RunError::Start {
        program: SystemTool::Wsl.file_name().into(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, message),
    })
}

struct Problem {
    message: String,
    uncertain: bool,
}

impl From<String> for Problem {
    fn from(message: String) -> Self {
        Self {
            message,
            uncertain: false,
        }
    }
}

struct Session<'a, B> {
    distro: &'a str,
    bridge: &'a mut B,
    notices: Vec<String>,
    errors: Vec<String>,
    write_attempted: bool,
}

fn transaction<T, B: Bridge>(
    distro: &str,
    bridge: &mut B,
    work: impl FnOnce(&mut Session<'_, B>) -> Result<T, Problem>,
) -> MountOutcome<T> {
    let mut session = Session {
        distro,
        bridge,
        notices: vec![],
        errors: vec![],
        write_attempted: false,
    };
    let result = session.verify().and_then(|_| work(&mut session));
    let uncertain = result.as_ref().err().is_some_and(|error| error.uncertain);
    MountOutcome {
        result: result.map_err(|error| {
            if uncertain {
                format!("{} Earlier Linux changes may have completed. No automatic replay is safe; inspect the partition before retrying.", error.message)
            } else {
                error.message
            }
        }),
        notices: session.notices,
        errors: session.errors,
        uncertain,
    }
}

impl<B: Bridge> Session<'_, B> {
    fn verify_disk(&mut self, disk: &Disk, prevent_windows_mount: bool) -> Result<(), Problem> {
        let target = DiskRef {
            number: disk.number,
            size: disk.size,
            device_id: disk.device_id.clone(),
        };
        self.bridge
            .verify_disk(&target, prevent_windows_mount)
            .map_err(Problem::from)
    }

    fn verify(&mut self) -> Result<(), Problem> {
        validate_distro(self.distro)?;
        let output = self
            .bridge
            .start(self.distro)
            .map_err(|error| format!("Couldn't start the WSL distribution: {error}"))?;
        if !output.status.success() {
            return Err(format!("WSL read command failed: {}", process_message(&output)).into());
        }
        let release = decode_output(&output.stdout);
        if !is_wsl2_kernel(&release) {
            return Err(format!(
                "The selected distribution is not running a verifiable WSL 2 kernel ({}).",
                release.trim()
            )
            .into());
        }
        Ok(())
    }

    fn read(&mut self, args: &[&str]) -> Result<Output, Problem> {
        self.bridge
            .read(self.distro, args)
            .map_err(|error| format!("Couldn't read WSL mount state: {error}").into())
    }

    fn text(&mut self, args: &[&str]) -> Result<String, Problem> {
        let output = self.read(args)?;
        if !output.status.success() {
            return Err(format!("WSL read command failed: {}", process_message(&output)).into());
        }
        Ok(decode_output(&output.stdout))
    }

    fn mutate(&mut self, args: &[&str]) -> Result<(), Problem> {
        let captured = self.bridge.mutate(self.distro, args);
        self.write_attempted |= !matches!(&captured, Err(RunError::Start { .. }));
        let captured = captured.map_err(|error| {
            let uncertain = !matches!(&error, RunError::Start { .. });
            Problem {
                message: if uncertain {
                    format!("Couldn't finish WSL mount command: {error} A stopped Windows client is not proof the Linux-side action stopped.")
                } else {
                    format!("Couldn't start WSL mount command: {error}")
                },
                uncertain,
            }
        })?;
        if captured.truncated {
            self.notices.push(
                "Additional WSL command output was discarded at its byte limit; the command was allowed to finish.".into()
            );
        }
        if !captured.output.status.success() {
            return Err(Problem {
                message: format!(
                    "WSL mount command failed: {}",
                    process_message(&captured.output)
                ),
                uncertain: true,
            });
        }
        Ok(())
    }

    fn helper(&mut self, disk: &Disk, attach: bool) -> Result<(), Problem> {
        let target = DiskRef {
            number: disk.number,
            size: disk.size,
            device_id: disk.device_id.clone(),
        };
        let action = if attach {
            HelperAction::AttachLinuxDisk { disk: target }
        } else {
            HelperAction::DetachLinuxDisk { disk: target }
        };
        let completion = self.bridge.helper(action);
        self.errors.extend(completion.exit_error);
        match completion.result {
            Ok(message) => {
                self.notices.push(message);
                Ok(())
            }
            Err(message) => Err(Problem {
                message,
                uncertain: true,
            }),
        }
    }

    fn devices(&mut self) -> Result<Vec<BlockDevice>, Problem> {
        let text = self.text(&[
            "lsblk",
            "--json",
            "--bytes",
            "--output",
            "NAME,TYPE,SIZE,SERIAL,PARTN,FSTYPE,MOUNTPOINTS,START",
        ])?;
        #[derive(Deserialize)]
        struct Devices {
            blockdevices: Vec<BlockDevice>,
        }
        serde_json::from_str::<Devices>(&text)
            .map(|data| data.blockdevices)
            .map_err(|error| format!("WSL returned invalid block-device data: {error}").into())
    }

    fn partition(
        &mut self,
        disk: &Disk,
        partition: &Partition,
    ) -> Result<(String, String), Problem> {
        let devices = self.devices()?;
        let root = find_disk(&devices, disk.size, &disk.serial)?.ok_or_else(|| {
            "The selected physical disk isn't attached to this WSL distribution.".to_owned()
        })?;
        let part = find_partition(root, partition.number, partition.offset, partition.length)?;
        let fs = part
            .fstype
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        mount_options(&fs, false)?;
        Ok((format!("/dev/{}", safe_device_name(&part.name)?), fs))
    }

    fn source(&mut self, point: &str) -> Result<Option<String>, Problem> {
        let output = self.read(&["findmnt", "-rn", "--mountpoint", point, "-o", "SOURCE"])?;
        if output.status.success() {
            let source = decode_output(&output.stdout).trim().to_owned();
            if source.is_empty() {
                return Err("WSL reported a mount without a verifiable source."
                    .to_owned()
                    .into());
            }
            Ok(Some(source))
        } else if output.status.code() == Some(1) {
            Ok(None)
        } else {
            Err(format!(
                "Couldn't inspect the Linux mount point {point}: {}",
                process_message(&output)
            )
            .into())
        }
    }

    fn mounted(&mut self, device: &str, point: &str) -> Result<bool, Problem> {
        match self.source(point)? {
            Some(source) if source != device => Err(format!("The WSL mount path is occupied by {source}, not the selected partition {device}; refusing to replace it.").into()),
            Some(_) => Ok(true),
            None => Ok(false),
        }
    }

    fn writable(&mut self, point: &str) -> Result<bool, Problem> {
        let options = self.text(&["findmnt", "-rn", "--mountpoint", point, "-o", "OPTIONS"])?;
        if !matches!(options.trim().split(',').next(), Some("ro" | "rw")) {
            return Err(format!(
                "WSL did not report verifiable read-only/read-write options for {point}."
            )
            .into());
        }
        Ok(is_rw_options(options.trim()))
    }

    fn mount_device(
        &mut self,
        device: &str,
        fs: &str,
        point: &str,
        writable: bool,
    ) -> Result<(), Problem> {
        self.mutate(&[
            "mount",
            "-t",
            fs,
            "-o",
            mount_options(fs, writable)?,
            device,
            point,
        ])
    }

    fn detach_unused(&mut self, disk: &Disk) -> Result<bool, Problem> {
        let devices = self.devices()?;
        let root = find_disk(&devices, disk.size, &disk.serial)?.ok_or_else(|| {
            "The disk disappeared from WSL; detachment wasn't attempted.".to_owned()
        })?;
        if has_mounts(root) {
            return Ok(false);
        }
        self.helper(disk, false)?;
        Ok(true)
    }
}

pub(super) fn mount(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    writable: bool,
    bridge: &mut impl Bridge,
) -> MountOutcome<(PathBuf, bool)> {
    transaction(distro, bridge, |session| {
        session.verify_disk(disk, true)?;
        let devices = session.devices()?;
        let attached_here = if find_disk(&devices, disk.size, &disk.serial)?.is_none() {
            session.helper(disk, true)?;
            true
        } else {
            false
        };
        let result = (|| {
            let (device, fs) = session.partition(disk, partition)?;
            let point = mount_point(disk.number, partition.number);
            if !session.mounted(&device, &point)? {
                session.mutate(&["mkdir", "-p", &point])?;
                session.mount_device(&device, &fs, &point, writable)?;
            }
            Ok((
                mount_path(distro, disk.number, partition.number),
                session.writable(&point)?,
            ))
        })();
        let mut error: Problem = match result {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        error.uncertain |= session.write_attempted;
        if !attached_here {
            return Err(error);
        }
        if error.uncertain {
            return Err(Problem {
                message: format!(
                    "{} The disk was left attached rather than detach underneath a possible Linux mutation.",
                    error.message
                ),
                uncertain: true,
            });
        }
        match session.detach_unused(disk) {
            Ok(true) => Err(error),
            Ok(false) => Err(format!(
                "{} The disk remains attached because another partition is mounted.",
                error.message
            )
            .into()),
            Err(cleanup) => Err(Problem {
                message: format!(
                    "{} The disk may remain attached because cleanup couldn't be confirmed: {}",
                    error.message, cleanup.message
                ),
                uncertain: true,
            }),
        }
    })
}

pub(super) fn unmount(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    bridge: &mut impl Bridge,
) -> MountOutcome<String> {
    transaction(distro, bridge, |session| {
        session.verify_disk(disk, false)?;
        let (device, _) = session.partition(disk, partition)?;
        let point = mount_point(disk.number, partition.number);
        if session.mounted(&device, &point)? {
            session.mutate(&["umount", &point])?;
        }
        let detached = session.detach_unused(disk).map_err(|mut error| {
            error.uncertain |= session.write_attempted;
            error
        })?;
        if detached {
            Ok("Linux partition unmounted and disk detached from WSL.".into())
        } else {
            Ok("Partition unmounted; the disk remains attached because another partition is mounted in WSL.".into())
        }
    })
}

pub(super) fn remount(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    writable: bool,
    bridge: &mut impl Bridge,
) -> MountOutcome<(PathBuf, bool)> {
    transaction(distro, bridge, |session| {
        session.verify_disk(disk, true)?;
        let (device, fs) = session.partition(disk, partition)?;
        let point = mount_point(disk.number, partition.number);
        if !session.mounted(&device, &point)? {
            return Err("The partition isn't mounted any more; mount it again."
                .to_owned()
                .into());
        }
        let was = session.writable(&point)?;
        let path = mount_path(distro, disk.number, partition.number);
        if was == writable {
            return Ok((path, was));
        }
        session.mutate(&["umount", &point])?;
        if let Err(error) = session.mount_device(&device, &fs, &point, writable) {
            if error.uncertain {
                return Err(Problem {
                    message: format!(
                        "{} The old mode was not automatically remounted because the new mount's effects are unknown.",
                        error.message
                    ),
                    uncertain: true,
                });
            }
            let recovery: Result<(), Problem> = (|| {
                if session.mounted(&device, &point)? {
                    return Err("The mount point is occupied; recovery was not attempted."
                        .to_owned()
                        .into());
                }
                session.mount_device(&device, &fs, &point, was)?;
                if session.writable(&point)? != was {
                    return Err("The previous mode could not be verified after recovery."
                        .to_owned()
                        .into());
                }
                Ok(())
            })();
            return match recovery {
                Ok(()) => Err(format!("{} The original mode was restored.", error.message).into()),
                Err(recovery) => Err(Problem {
                    message: format!(
                        "{} Recovery also failed: {}",
                        error.message, recovery.message
                    ),
                    uncertain: true,
                }),
            };
        }
        let actual = session.writable(&point).map_err(|mut error| {
            error.uncertain = true;
            error
        })?;
        Ok((path, actual))
    })
}

pub(super) fn check(
    distro: &str,
    disk: &Disk,
    partition: &Partition,
    bridge: &mut impl Bridge,
) -> MountOutcome<Option<bool>> {
    transaction(distro, bridge, |session| {
        session.verify_disk(disk, false)?;
        let point = mount_point(disk.number, partition.number);
        let devices = session.devices()?;
        let Some(root) = find_disk(&devices, disk.size, &disk.serial)? else {
            return if session.source(&point)?.is_none() {
                Ok(None)
            } else {
                Err(
                    "The Linux mount path is occupied but its disk identity could not be matched."
                        .to_owned()
                        .into(),
                )
            };
        };
        let part = find_partition(root, partition.number, partition.offset, partition.length)?;
        let device = format!("/dev/{}", safe_device_name(&part.name)?);
        if session.mounted(&device, &point)? {
            Ok(Some(session.writable(&point)?))
        } else {
            Ok(None)
        }
    })
}

#[cfg(test)]
mod tests;
