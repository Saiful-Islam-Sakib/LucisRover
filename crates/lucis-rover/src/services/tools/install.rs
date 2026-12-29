use std::{ffi::OsStr, io, path::Path, process::Command};

use crate::platform::process::{
    MAX_OUTPUT, MutationOutput, OwnedProcess, RunError, capture_mutation, decode_windows_text,
};

use super::{Comp, Info, reads};
use crate::platform::system_info::{SystemTool, system_tool};

#[derive(Default)]
pub(super) struct InstallOutcome {
    pub warnings: Vec<String>,
}

impl InstallOutcome {
    pub fn message(&self, message: String) -> String {
        if self.warnings.is_empty() {
            message
        } else {
            format!("{message}\n{}", self.warnings.join("\n"))
        }
    }
}

pub(super) fn install(comp: Comp, info: &Info) -> Result<InstallOutcome, String> {
    install_using(comp, info, capture_mutation, elevated_code)
}

fn install_using(
    comp: Comp,
    info: &Info,
    run: impl FnOnce(&mut Command, usize) -> Result<MutationOutput, RunError>,
    elevate: impl FnOnce(&Path, &str) -> Result<u32, String>,
) -> Result<InstallOutcome, String> {
    install_using_with_rclone(comp, info, run, elevate, super::rclone::install_latest)
}

fn install_using_with_rclone(
    comp: Comp,
    info: &Info,
    run: impl FnOnce(&mut Command, usize) -> Result<MutationOutput, RunError>,
    elevate: impl FnOnce(&Path, &str) -> Result<u32, String>,
    install_rclone: impl FnOnce() -> Result<(), String>,
) -> Result<InstallOutcome, String> {
    match comp {
        Comp::Rclone if !info.installed() => {
            install_rclone()?;
            Ok(InstallOutcome::default())
        }
        Comp::Rclone if info.bundled => {
            let path = info
                .path
                .as_ref()
                .ok_or("The selected bundled rclone is missing.")?;
            accepted(
                run(
                    Command::new(path).args(["selfupdate", "--stable"]),
                    MAX_OUTPUT,
                ),
                false,
            )
        }
        Comp::Wsl => {
            let args = if info.installed() {
                "--update"
            } else {
                "--install --no-distribution"
            };
            let wsl = system_tool(SystemTool::Wsl)?;
            checked_elevation_exit(SystemTool::Wsl.file_name(), elevate(&wsl, args)?)?;
            Ok(InstallOutcome::default())
        }
        _ => {
            let id = comp.winget_id().ok_or("No installer is known.")?;
            let verb = if info.installed() {
                "upgrade"
            } else {
                "install"
            };
            let mut command = Command::new("winget");
            command.args([
                verb,
                "-e",
                "--id",
                id,
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ]);
            accepted(run(&mut command, MAX_OUTPUT), true)
        }
    }
}

fn accepted(
    result: Result<MutationOutput, RunError>,
    winget: bool,
) -> Result<InstallOutcome, String> {
    let captured = result.map_err(|error| {
        if let RunError::Start { source, .. } = &error {
            if winget && source.kind() == io::ErrorKind::NotFound {
                return format!(
                    "winget (App Installer) isn't available. Get it from the Microsoft Store.\n{error}\nNo installer process was started."
                );
            }
            return format!("{error}\nNo installer process was started.");
        }
        format!("{error}\nInstaller changes may be partial or unconfirmed. Recheck components before trying again; this action was not replayed.")
    })?;
    let shortened = captured.truncated.then_some(
        "Installer output exceeded the retained-output limit; excess output was drained without stopping the installer.",
    );
    if let Err(error) = reads::checked_stdout(&captured.output, None) {
        return Err(format!(
            "{error}\n{}Installer changes may be partial. Recheck components before trying again; this action was not replayed.",
            shortened
                .map(|note| format!("{note}\n"))
                .unwrap_or_default()
        ));
    }
    let mut warnings = Vec::new();
    if let Some(note) = shortened {
        warnings.push(note.to_owned());
    }
    let stderr = decode_windows_text(&captured.output.stderr);
    if !stderr.trim().is_empty() {
        warnings.push(format!(
            "Installer diagnostics:\n{}",
            reads::bounded_text(stderr.trim())
        ));
    }
    Ok(InstallOutcome { warnings })
}

fn elevated_code(executable: &Path, args: &str) -> Result<u32, String> {
    let process = OwnedProcess::elevated_visible(executable, OsStr::new(args)).map_err(|error| {
        if error.kind() == io::ErrorKind::Interrupted {
            "Cancelled.".to_owned()
        } else {
            format!("Couldn't confirm the elevated installer launch: {error}\nIf an installer started, its effects are unconfirmed. Recheck before retrying.")
        }
    })?;
    process.wait().map_err(|error| {
        format!("The installer started, but its exit could not be confirmed: {error}\nIts effects may be partial; recheck before retrying.")
    })
}

fn checked_elevation_exit(executable: &str, code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "{executable} finished with error code {code:#x}.\nChanges may be partial. Recheck before trying again; this action was not replayed."
        ))
    }
}

/// Runs a Windows program elevated, by full path, and checks its exit code.
pub(super) fn elevated(tool: SystemTool, args: &str) -> Result<(), String> {
    let path = system_tool(tool)?;
    checked_elevation_exit(tool.file_name(), elevated_code(&path, args)?)
}

#[cfg(test)]
mod tests {
    use std::{
        os::windows::process::ExitStatusExt,
        path::PathBuf,
        process::{ExitStatus, Output},
    };

    use super::*;

    fn finished(code: u32, truncated: bool) -> MutationOutput {
        MutationOutput {
            output: Output {
                status: ExitStatus::from_raw(code),
                stdout: b"installer output".to_vec(),
                stderr: Vec::new(),
            },
            truncated,
        }
    }

    #[test]
    fn bundled_install_uses_selected_executable_and_preserves_output_warnings() {
        let info = Info {
            path: Some(PathBuf::from(r"C:\owned\rclone.exe")),
            bundled: true,
            ..Default::default()
        };
        let outcome = install_using(
            Comp::Rclone,
            &info,
            |cmd, limit| {
                assert_eq!(cmd.get_program(), info.path.as_ref().unwrap().as_os_str());
                assert_eq!(
                    cmd.get_args().collect::<Vec<_>>(),
                    ["selfupdate", "--stable"]
                );
                assert_eq!(limit, MAX_OUTPUT);
                let mut result = finished(0, true);
                result.output.stderr = "diagnostic \u{00e9}\u{1f427}"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect();
                Ok(result)
            },
            |_, _| panic!("bundled installation must not elevate"),
        )
        .unwrap();
        let message = outcome.message("Installer finished.".to_owned());
        assert!(message.contains("without stopping"));
        assert!(message.contains("diagnostic \u{00e9}\u{1f427}"));
    }

    #[test]
    fn missing_rclone_uses_the_on_demand_installer_without_winget_or_elevation() {
        let mut installed = false;
        install_using_with_rclone(
            Comp::Rclone,
            &Info::default(),
            |_, _| panic!("the on-demand rclone path doesn't start a process"),
            |_, _| panic!("the on-demand rclone path doesn't elevate"),
            || {
                installed = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(installed);
    }

    #[test]
    fn winget_install_and_upgrade_keep_explicit_package_intent() {
        for installed in [false, true] {
            let info = Info {
                path: installed.then(|| PathBuf::from("git.exe")),
                ..Default::default()
            };
            install_using(
                Comp::Git,
                &info,
                |cmd, limit| {
                    assert_eq!(cmd.get_program(), "winget");
                    assert_eq!(
                        cmd.get_args().collect::<Vec<_>>(),
                        [
                            if installed { "upgrade" } else { "install" },
                            "-e",
                            "--id",
                            "Git.Git",
                            "--silent",
                            "--accept-package-agreements",
                            "--accept-source-agreements",
                            "--disable-interactivity",
                        ]
                    );
                    assert_eq!(limit, MAX_OUTPUT);
                    Ok(finished(0, false))
                },
                |_, _| panic!("winget owns its elevation"),
            )
            .unwrap();
        }
    }

    #[test]
    fn failed_installers_keep_partial_effects_and_never_accept_an_empty_listing_status() {
        let error = install_using(
            Comp::Git,
            &Info::default(),
            |_, _| {
                let mut result = finished(0x8A15_0014, true);
                result.output.stderr = b"installer failure".to_vec();
                Ok(result)
            },
            |_, _| unreachable!(),
        )
        .err()
        .unwrap();
        assert!(error.contains("installer failure"));
        assert!(error.contains("partial"));
        assert!(error.contains("without stopping"));
        assert!(error.contains("not replayed"));
        let error = install_using(
            Comp::Git,
            &Info::default(),
            |_, _| {
                Err(RunError::Io {
                    operation: "wait for installer",
                    source: io::Error::other("exit unavailable"),
                })
            },
            |_, _| unreachable!(),
        )
        .err()
        .unwrap();
        assert!(error.contains("exit unavailable"));
        assert!(error.contains("unconfirmed"));
    }

    #[test]
    fn wsl_keeps_its_install_update_arguments_and_checked_elevated_exit() {
        for installed in [false, true] {
            let info = Info {
                path: installed.then(|| PathBuf::from("wsl.exe")),
                ..Default::default()
            };
            let error = install_using(
                Comp::Wsl,
                &info,
                |_, _| {
                    panic!("WSL must use its visible elevated owner");
                },
                |executable, args| {
                    assert_eq!(executable, system_tool(SystemTool::Wsl).unwrap());
                    assert_eq!(
                        args,
                        if installed {
                            "--update"
                        } else {
                            "--install --no-distribution"
                        }
                    );
                    Ok(7)
                },
            )
            .err()
            .unwrap();
            assert!(error.contains("0x7"));
            assert!(error.contains("partial"));
        }
    }
}
