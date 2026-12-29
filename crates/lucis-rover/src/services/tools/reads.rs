use std::{
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::AtomicBool,
    time::Duration,
};

use crate::platform::{
    process::{MAX_OUTPUT, RunError, capture_bytes, decode_windows_text},
    system_info::{SystemTool, system_tool},
};

use super::Info;

pub(super) fn bounded_text(text: &str) -> String {
    const LIMIT: usize = 8192;
    if text.chars().count() <= LIMIT {
        return text.to_owned();
    }
    let head: String = text.chars().take(LIMIT / 2).collect();
    let mut tail: Vec<char> = text.chars().rev().take(LIMIT / 2).collect();
    tail.reverse();
    format!(
        "{head}\n[Output shortened; middle omitted.]\n{}",
        tail.into_iter().collect::<String>()
    )
}

pub(super) fn checked_stdout(output: &Output, empty_status: Option<u32>) -> Result<String, String> {
    if output.status.success()
        || empty_status.is_some_and(|code| {
            output
                .status
                .code()
                .is_some_and(|value| value as u32 == code)
        })
    {
        return Ok(decode_windows_text(&output.stdout));
    }
    let stderr = decode_windows_text(&output.stderr);
    let text = if stderr.trim().is_empty() {
        decode_windows_text(&output.stdout)
    } else {
        stderr
    };
    let detail = bounded_text(text.trim());
    Err(format!(
        "The command failed ({}).{}",
        output.status,
        if detail.is_empty() {
            String::new()
        } else {
            format!("\n{detail}")
        }
    ))
}

pub(super) fn is_version(value: &str) -> bool {
    value.len() <= 128
        && value.starts_with(|c: char| c.is_ascii_digit())
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(super) fn command_info(
    path: Option<PathBuf>,
    bundled: bool,
    args: &[&str],
    parse: fn(&str) -> Option<String>,
    cancel: Option<&AtomicBool>,
) -> Info {
    let Some(path) = path else {
        return Info::default();
    };
    let result = capture_bytes(
        Command::new(&path).args(args),
        Duration::from_secs(15),
        cancel,
        MAX_OUTPUT,
    )
    .map_err(|error| error.to_string())
    .and_then(|output| checked_stdout(&output, None))
    .and_then(|text| parsed_version(&text, parse));
    info(Some(path), bundled, result)
}

pub(super) fn file_info(path: Option<PathBuf>) -> Info {
    let result = path.as_deref().map(lucis_rover_platform::fs::file_version);
    let (version, error) = match result {
        None => (None, None),
        Some(Ok(version)) => (version, None),
        Some(Err(error)) => (
            None,
            Some(format!("Couldn't read the file version: {error}")),
        ),
    };
    Info {
        path,
        version,
        bundled: false,
        error,
    }
}

fn parsed_version(text: &str, parse: fn(&str) -> Option<String>) -> Result<String, String> {
    parse(text)
        .filter(|value| is_version(value))
        .ok_or_else(|| "The version response was not recognized.".to_owned())
}

fn info(path: Option<PathBuf>, bundled: bool, result: Result<String, String>) -> Info {
    let (version, error) = match result {
        Ok(version) => (Some(version), None),
        Err(error) => (None, Some(error)),
    };
    Info {
        path,
        version,
        bundled,
        error,
    }
}

pub(super) fn rclone_version(text: &str) -> Option<String> {
    text.lines()
        .next()?
        .trim()
        .strip_prefix("rclone v")
        .map(str::to_owned)
}

pub(super) fn git_version(text: &str) -> Option<String> {
    let version = text.trim().strip_prefix("git version ")?;
    Some(
        version
            .split(".windows")
            .next()
            .unwrap_or(version)
            .to_owned(),
    )
}

pub(super) fn wsl_info(cancel: Option<&AtomicBool>) -> Info {
    wsl_info_using(cancel, capture_bytes)
}

fn wsl_info_using(
    cancel: Option<&AtomicBool>,
    capture: impl FnOnce(&mut Command, Duration, Option<&AtomicBool>, usize) -> Result<Output, RunError>,
) -> Info {
    let wsl = match system_tool(SystemTool::Wsl) {
        Ok(wsl) => wsl,
        Err(error) => return info(None, false, Err(error)),
    };
    let result = capture(
        Command::new(&wsl).arg("--version"),
        Duration::from_secs(30),
        cancel,
        MAX_OUTPUT,
    )
    .map_err(|error| error.to_string())
    .and_then(|output| checked_stdout(&output, None));
    let path = result.as_ref().ok().map(|_| wsl.clone());
    let result = result.and_then(|text| {
        parsed_version(&text, |text| {
            text.lines()
                .next()?
                .rsplit(':')
                .next()
                .map(|v| v.trim().to_owned())
        })
    });
    info(path, false, result)
}

#[cfg(test)]
mod tests {
    use std::{os::windows::process::ExitStatusExt, process::ExitStatus};

    use super::*;

    #[test]
    fn wsl_version_capture_is_bounded_cancellable_and_decodes_native_text() {
        let cancel = AtomicBool::new(false);
        let result = wsl_info_using(Some(&cancel), |cmd, timeout, seen, max_output| {
            assert_eq!(cmd.get_program(), system_tool(SystemTool::Wsl).unwrap());
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--version"]);
            assert_eq!(timeout, Duration::from_secs(30));
            assert!(std::ptr::eq(seen.unwrap(), &cancel));
            assert_eq!(max_output, MAX_OUTPUT);
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: "WSL \u{00e9}\u{1f427}: 2.6.1.0\r\nKernel: 6.6.0\r\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
                stderr: Vec::new(),
            })
        });
        assert!(result.installed());
        assert_eq!(result.version.as_deref(), Some("2.6.1.0"));
        assert!(result.error.is_none());
    }

    #[test]
    fn failed_or_unrecognized_version_queries_retain_diagnostics() {
        let result = wsl_info_using(None, |_, _, _, _| Err(RunError::TimedOut));
        assert!(!result.installed());
        assert!(result.error.unwrap().contains("too long"));
        let result = wsl_info_using(None, |_, _, _, _| {
            Ok(Output {
                status: ExitStatus::from_raw(7),
                stdout: Vec::new(),
                stderr: b"WSL version unavailable".to_vec(),
            })
        });
        assert!(result.error.unwrap().contains("WSL version unavailable"));
        let result = wsl_info_using(None, |_, _, _, _| {
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: b"unrecognized response".to_vec(),
                stderr: Vec::new(),
            })
        });
        assert!(result.installed());
        assert!(result.version.is_none());
        assert!(result.error.unwrap().contains("not recognized"));
    }

    #[test]
    fn bounded_diagnostics_preserve_unicode_head_and_tail() {
        let text = format!("head{}tail", "\u{1f427}".repeat(10_000));
        let bounded = bounded_text(&text);
        assert!(bounded.starts_with("head"));
        assert!(bounded.ends_with("tail"));
        assert!(bounded.contains("middle omitted"));
        assert!(bounded.chars().count() < 8300);
    }
}
