use std::{
    collections::{HashMap, HashSet},
    process::{Command, Output},
    sync::atomic::AtomicBool,
};

use crate::platform::process::{MAX_OUTPUT, RunError, capture_bytes, decode_windows_text};

use super::{Comp, Info, reads};

#[derive(Clone)]
pub struct CheckOutput {
    pub source: &'static str,
    pub text: String,
}

#[derive(Default)]
pub(super) struct UpdateCheck {
    pub available: HashMap<Comp, String>,
    pub checked: HashSet<Comp>,
    pub errors: Vec<String>,
    pub output: Vec<CheckOutput>,
}

impl UpdateCheck {
    pub fn message(&self) -> Result<String, String> {
        let summary = match self.available.len() {
            0 => "No updates were reported by this check.".to_owned(),
            1 => "1 update was reported.".to_owned(),
            n => format!("{n} updates were reported."),
        };
        if self.errors.is_empty() {
            Ok(summary)
        } else {
            Err(format!(
                "Update check incomplete. {summary}\n{}",
                self.errors.join("\n")
            ))
        }
    }
}

pub(super) fn check(info: &HashMap<Comp, Info>, cancel: Option<&AtomicBool>) -> UpdateCheck {
    check_using(info, |cmd, secs| {
        capture_bytes(
            cmd,
            std::time::Duration::from_secs(secs),
            cancel,
            MAX_OUTPUT,
        )
    })
}

pub(super) fn check_using(
    info: &HashMap<Comp, Info>,
    mut run: impl FnMut(&mut Command, u64) -> Result<Output, RunError>,
) -> UpdateCheck {
    let mut report = UpdateCheck::default();
    let bundled = info.get(&Comp::Rclone).filter(|info| info.bundled);
    let mut cmd = Command::new("winget");
    cmd.args([
        "upgrade",
        "--include-unknown",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]);
    match source(&mut report, "WinGet", run(&mut cmd, 300), Some(0x8A15_0014)) {
        Ok(out) => {
            report.available.extend(
                parse_winget_upgrades(&out)
                    .into_iter()
                    .filter(|(comp, _)| bundled.is_none() || *comp != Comp::Rclone),
            );
            report.checked.extend(
                Comp::ALL
                    .into_iter()
                    .filter(|comp| comp.winget_id().is_some())
                    .filter(|comp| bundled.is_none() || *comp != Comp::Rclone),
            );
        }
        Err(error) => report.errors.push(format!("WinGet: {error}")),
    }
    if let Some(info) = bundled {
        let result = info
            .path
            .as_ref()
            .ok_or_else(|| "The selected bundled rclone path is missing.".to_owned())
            .and_then(|path| {
                source(
                    &mut report,
                    "Bundled rclone",
                    run(Command::new(path).args(["selfupdate", "--check"]), 60),
                    None,
                )
            })
            .and_then(|out| parse_rclone_check(&out));
        match result {
            Ok(version) => {
                report.checked.insert(Comp::Rclone);
                if let Some(version) = version {
                    report.available.insert(Comp::Rclone, version);
                }
            }
            Err(error) => report.errors.push(format!("Bundled rclone: {error}")),
        }
    }
    report
}

fn source(
    report: &mut UpdateCheck,
    label: &'static str,
    result: Result<Output, RunError>,
    empty_status: Option<u32>,
) -> Result<String, String> {
    let output = result.map_err(|error| error.to_string())?;
    let stdout = decode_windows_text(&output.stdout);
    let stderr = decode_windows_text(&output.stderr);
    let text = if stderr.trim().is_empty() {
        stdout.clone()
    } else {
        format!("{stdout}\nStandard error:\n{stderr}")
    };
    if !text.trim().is_empty() {
        report.output.push(CheckOutput {
            source: label,
            text: reads::bounded_text(&text),
        });
    }
    reads::checked_stdout(&output, empty_status)
}

/// Rows of `winget upgrade` look like `Name  Id  Version  Available  Source`.
pub(super) fn parse_winget_upgrades(out: &str) -> HashMap<Comp, String> {
    let mut found = HashMap::new();
    for line in out.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for c in Comp::ALL {
            let Some(id) = c.winget_id() else { continue };
            if let Some(i) = words.iter().position(|w| w.eq_ignore_ascii_case(id))
                && let Some(avail) = words.get(i + 2)
            {
                found.insert(c, (*avail).to_owned());
            }
        }
    }
    found
}

/// `rclone selfupdate --check` prints `yours:  1.66.0` and `latest: 1.68.1  (released ...)`.
pub(super) fn parse_rclone_check(out: &str) -> Result<Option<String>, String> {
    let field = |name: &str| {
        out.lines()
            .find_map(|l| l.trim().strip_prefix(name))
            .and_then(|r| r.split_whitespace().next())
            .map(|v| v.trim_start_matches('v').to_owned())
    };
    let (yours, latest) = (
        field("yours:").filter(|value| reads::is_version(value)),
        field("latest:").filter(|value| reads::is_version(value)),
    );
    let (Some(yours), Some(latest)) = (yours, latest) else {
        return Err(
            "The update response did not contain recognizable current/latest versions.".into(),
        );
    };
    Ok((yours != latest).then_some(latest))
}

#[cfg(test)]
mod tests {
    use std::{io, os::windows::process::ExitStatusExt, path::PathBuf, process::ExitStatus};

    use super::*;

    fn output(text: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(0),
            stdout: text.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    fn bundled_info() -> HashMap<Comp, Info> {
        HashMap::from([(
            Comp::Rclone,
            Info {
                path: Some(PathBuf::from(r"C:\owned\rclone.exe")),
                bundled: true,
                ..Default::default()
            },
        )])
    }

    #[test]
    fn failed_source_is_not_a_successful_empty_check() {
        let report = check_using(&HashMap::new(), |_, _| {
            Err(RunError::Io {
                operation: "query source",
                source: io::Error::other("source is unavailable"),
            })
        });
        assert!(report.available.is_empty());
        let error = report
            .message()
            .expect_err("a failed check cannot be up to date");
        assert!(error.contains("source is unavailable"));
    }

    #[test]
    fn malformed_bundled_check_keeps_readable_updates_and_its_error() {
        let report = check_using(&bundled_info(), |cmd, _| {
            if cmd.get_program() == "winget" {
                Ok(output("Git Git.Git 2.44.0 2.47.1 winget\n"))
            } else {
                Ok(output("an unexpected response"))
            }
        });
        assert_eq!(
            report.available.get(&Comp::Git).map(String::as_str),
            Some("2.47.1")
        );
        assert!(
            report.message().is_err(),
            "an unrecognized rclone response is not a successful no-update result"
        );
    }

    #[test]
    fn bundled_rclone_does_not_inherit_the_system_copys_update() {
        let report = check_using(&bundled_info(), |cmd, _| {
            if cmd.get_program() == "winget" {
                Ok(output("rclone Rclone.Rclone 1.66.0 1.69.0 winget\n"))
            } else {
                assert_eq!(cmd.get_program(), r"C:\owned\rclone.exe");
                Ok(output("yours: 1.68.1\nlatest: 1.68.1\n"))
            }
        });
        assert!(report.message().is_ok());
        assert!(!report.available.contains_key(&Comp::Rclone));
    }

    #[test]
    fn absent_winget_matches_are_empty_but_other_exit_codes_and_warnings_survive() {
        let report = check_using(&HashMap::new(), |_, _| {
            let mut out = output("No installed package found.");
            out.status = ExitStatus::from_raw(0x8A15_0014);
            Ok(out)
        });
        assert!(report.message().is_ok());
        assert!(report.checked.contains(&Comp::Git));
        assert!(!report.checked.contains(&Comp::Wsl));
        let report = check_using(&HashMap::new(), |_, _| {
            let mut out = output("readable partial output");
            out.status = ExitStatus::from_raw(0x8A15_0015);
            out.stderr = "source failed"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            Ok(out)
        });
        assert!(report.message().unwrap_err().contains("source failed"));
        assert!(report.checked.is_empty());
        assert!(report.output[0].text.contains("readable partial output"));
        assert!(report.output[0].text.contains("source failed"));
        let report = check_using(&HashMap::new(), |_, _| {
            let mut out = output("No upgrades reported.");
            out.stderr = b"Some source results were unavailable.".to_vec();
            Ok(out)
        });
        assert!(report.message().unwrap().contains("reported"));
        assert!(
            report.output[0]
                .text
                .contains("source results were unavailable")
        );
    }
}
