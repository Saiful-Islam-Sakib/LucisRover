use super::*;
use crate::testutil::parse_parameters;
use std::{ffi::OsString, os::windows::ffi::OsStringExt};

#[test]
fn elevated_parameters_keep_drive_and_share_roots() {
    for folder in [r"C:\", r"\\server\share\", r"\\?\C:\"] {
        let folder = Path::new(folder);
        let encoded = elevation_parameters(Some(folder)).unwrap();
        assert_eq!(parse_parameters(&encoded), [folder.as_os_str().to_owned()]);
    }
    assert!(parse_parameters(&elevation_parameters(None).unwrap()).is_empty());
}

#[test]
fn elevated_parameters_keep_native_folder_instead_of_display_alias() {
    let mut folder = OsString::from(r"C:\native ");
    folder.push(OsString::from_wide(&[0xd800, b'x' as u16]));
    folder.push(r". \");
    let encoded = elevation_parameters(Some(Path::new(&folder))).unwrap();
    assert_eq!(parse_parameters(&encoded), [folder]);
}

#[test]
fn elevated_parameters_reject_nul_before_dispatch() {
    assert_eq!(
        elevation_parameters(Some(Path::new("C:\\safe\0different")))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn terminal_preparation_rejects_unrepresentable_native_and_nul_locations() {
    for prefix in [r"C:\native-", r"\\wsl.localhost\Ubuntu\native-"] {
        let mut folder = OsString::from(prefix);
        folder.push(OsString::from_wide(&[0xd800, b'x' as u16]));
        assert!(
            terminal_commands(Path::new(&folder)).is_err(),
            "The UTF-8 Windows Terminal CLI must not receive a display alias."
        );
    }
    for folder in [
        "C:\\safe\0different",
        "\\\\wsl.localhost\\Ubuntu\\safe\0different",
    ] {
        assert!(terminal_commands(Path::new(folder)).is_err());
    }
}

#[test]
fn terminal_preparation_keeps_native_windows_namespace() {
    for folder in [
        r"\\?\C:\literal. \folder",
        r"\\?\UNC\server\share\literal. \folder",
        r"\\?\Volume{00000000-0000-0000-0000-000000000001}\folder",
    ] {
        let (terminal, _) = terminal_commands(Path::new(folder)).unwrap();
        let args: Vec<_> = terminal.get_args().collect();
        assert_eq!(args[1], folder);
    }
}

#[test]
fn terminal_fallback_treats_curly_quotes_and_metacharacters_as_path_data() {
    for folder in [
        r"C:\ordinary 'quote;$(literal)`name",
        "C:\\curly\u{2019}quote",
        "C:\\left\u{2018}right\u{2019}quotes",
    ] {
        let (_, fallback) = terminal_commands(Path::new(folder)).unwrap();
        let source = fallback.get_args().last().unwrap();
        let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut command = Command::new(program);
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"$ErrorActionPreference = 'Stop'
function Set-Location {
    param([string]$LiteralPath)
    $bytes = [Text.Encoding]::Unicode.GetBytes($LiteralPath)
    [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
}
& ([scriptblock]::Create($env:LUCIS_ROVER_TEST_TERMINAL_SOURCE))"#,
            ])
            .env("LUCIS_ROVER_TEST_TERMINAL_SOURCE", source)
            .envs(
                fallback
                    .get_envs()
                    .filter_map(|(name, value)| value.map(|value| (name, value))),
            );
        let output = crate::process::capture_bytes(
            &mut command,
            std::time::Duration::from_secs(15),
            None,
            64 * 1024,
        )
        .unwrap();
        assert!(
            output.status.success(),
            "Owned no-profile PowerShell failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: Vec<_> = folder.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn terminal_preparation_preserves_wsl_distribution_and_literal_folder() {
    for prefix in [r"\\wsl.localhost\", r"\\wsl$\", r"\\?\UNC\wsl.localhost\"] {
        let folder = format!("{prefix}Ubuntu-\u{03b1}\\home\\a'b; c. ");
        let (terminal, fallback) = terminal_commands(Path::new(&folder)).unwrap();
        let expected = [
            "--distribution",
            "Ubuntu-\u{03b1}",
            "--cd",
            "/home/a'b; c. ",
        ];
        assert_eq!(fallback.get_program(), "wsl.exe");
        assert_eq!(fallback.get_args().collect::<Vec<_>>(), expected);
        let args = terminal.get_args().collect::<Vec<_>>();
        assert_eq!(args[0], "wsl.exe");
        assert_eq!(args[4], r"/home/a'b\; c. ");
    }
}
