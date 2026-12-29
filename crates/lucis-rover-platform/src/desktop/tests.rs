use super::*;

#[test]
fn shell_dispatch_retains_native_inputs_and_waits_for_file_dispatch() {
    let mut folder = std::ffi::OsString::from(r"C:\owned\");
    folder.push(OsString::from_wide(&[0xd800, b'x' as u16]));
    let folder = PathBuf::from(folder);
    let file = folder.join("sample.exe");
    let parameters = elevation_parameters(None, Some(Path::new(r"C:\"))).unwrap();
    assert!(
        shell_execute_with(&file, "runas", Some(&parameters), |info| {
            assert_ne!(info.fMask & SEE_MASK_NOASYNC, 0);
            assert_eq!(info.nShow, SW_SHOWNORMAL.0);
            // SAFETY: The injected synchronous dispatch borrows the producer's live terminated data.
            unsafe {
                assert_eq!(OsString::from_wide(info.lpFile.as_wide()), file.as_os_str());
                assert_eq!(
                    OsString::from_wide(info.lpDirectory.as_wide()),
                    folder.as_os_str()
                );
                assert_eq!(
                    info.lpVerb.as_wide(),
                    &"runas".encode_utf16().collect::<Vec<_>>()
                );
                assert_eq!(
                    info.lpParameters.as_wide(),
                    &parameters[..parameters.len() - 1]
                );
            }
            Ok(())
        })
        .unwrap()
    );
}

#[test]
fn shell_dispatch_rejects_nul_and_literal_aliases_before_native_effects() {
    for (path, verb) in [
        (Path::new("C:\\owned\\file\0alias"), "open"),
        (Path::new(r"C:\owned\literal. \file"), "open"),
        (Path::new(r"C:\owned\file"), "open\0other"),
    ] {
        assert!(
            shell_execute_with(path, verb, None, |_| {
                panic!("Invalid shell input reached native dispatch")
            })
            .is_err()
        );
    }
}

#[test]
fn shell_dispatch_balances_com_and_only_treats_native_cancellation_as_declined() {
    std::thread::spawn(|| {
        let file = Path::new(r"C:\owned\sample.exe");
        assert!(shell_execute_with(file, "open", None, |_| Ok(())).unwrap());
        assert!(
            !shell_execute_with(file, "runas", None, |_| {
                Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::ERROR_CANCELLED.to_hresult(),
                ))
            })
            .unwrap()
        );
        let error = shell_execute_with(file, "runas", None, |_| {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
            ))
        })
        .unwrap_err();
        assert!(error.contains('5'), "{error}");
        let apartment = crate::com::Apartment::mta().unwrap();
        let error = shell_execute_with(file, "open", None, |_| {
            panic!("A failed COM initialization reached dispatch")
        })
        .unwrap_err();
        assert!(error.contains("initialize"), "{error}");
        drop(apartment);
    })
    .join()
    .unwrap();
}
use crate::testutil::parse_parameters;
use std::{ffi::OsString, os::windows::ffi::OsStringExt};

#[test]
fn elevated_parameters_keep_drive_and_share_roots() {
    for folder in [r"C:\", r"\\server\share\", r"\\?\C:\"] {
        let folder = Path::new(folder);
        let encoded = elevation_parameters(None, Some(folder)).unwrap();
        assert_eq!(parse_parameters(&encoded), [folder.as_os_str().to_owned()]);
    }
    assert!(parse_parameters(&elevation_parameters(None, None).unwrap()).is_empty());
}

#[test]
fn elevated_parameters_keep_native_folder_instead_of_display_alias() {
    let mut folder = OsString::from(r"C:\native ");
    folder.push(OsString::from_wide(&[0xd800, b'x' as u16]));
    folder.push(r". \");
    let encoded = elevation_parameters(None, Some(Path::new(&folder))).unwrap();
    assert_eq!(parse_parameters(&encoded), [folder]);
}

#[test]
fn elevated_parameters_reject_nul_before_dispatch() {
    assert_eq!(
        elevation_parameters(None, Some(Path::new("C:\\safe\0different")))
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
        assert_eq!(
            fallback.get_program(),
            crate::system_info::system_tool(crate::system_info::SystemTool::PowerShell).unwrap()
        );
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
            std::time::Duration::from_secs(60),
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
        let wsl = crate::system_info::system_tool(crate::system_info::SystemTool::Wsl).unwrap();
        assert_eq!(fallback.get_program(), wsl);
        assert_eq!(fallback.get_args().collect::<Vec<_>>(), expected);
        let args = terminal.get_args().collect::<Vec<_>>();
        assert_eq!(args[0], wsl);
        assert_eq!(args[4], r"/home/a'b\; c. ");
    }
}

#[test]
fn explorer_reveal_prepares_exact_owned_native_identifiers_without_dispatch() {
    use crate::{fs::FileReference, testutil::Temp};
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromIDList};

    let temp = Temp::new();
    let ordinary = temp.0.join("ordinary,quoted.txt");
    let native = temp.0.join(OsString::from_wide(&[0xd800, b'x' as u16]));
    let alias = temp.0.join(OsString::from_wide(&[0xfffd, b'x' as u16]));
    for (path, contents) in [
        (&ordinary, &b"ordinary"[..]),
        (&native, &b"native"[..]),
        (&alias, &b"alias"[..]),
    ] {
        std::fs::write(path, contents).unwrap();
    }
    let mut extended = OsString::from(r"\\?\");
    extended.push(ordinary.as_os_str());
    for path in [
        &temp.0,
        &ordinary,
        &PathBuf::from(extended),
        &native,
        &alias,
    ] {
        reveal_with(path, |identifier| {
            // SAFETY: The owned ID list and COM apartment remain live through this probe.
            let item: IShellItem = unsafe { SHCreateItemFromIDList(identifier.as_ptr()) }
                .map_err(crate::error::io_error)?;
            let actual = crate::testutil::shell_item_path(&item);
            assert_eq!(
                FileReference::open(&actual)?.identity(),
                FileReference::open(path)?.identity()
            );
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(std::fs::read(&native).unwrap(), b"native");
    assert_eq!(std::fs::read(&alias).unwrap(), b"alias");
}

#[test]
fn explorer_reveal_rejects_normalized_aliases_before_dispatch() {
    use crate::testutil::Temp;

    let temp = Temp::new();
    let alias = temp.0.join("literal");
    let literal = temp.0.join("literal. ");
    std::fs::create_dir(&alias).unwrap();
    std::fs::create_dir(lucis_rover_core::path::os_path(&literal)).unwrap();
    let file = alias.join("sample.txt");
    std::fs::write(&file, b"alias").unwrap();
    std::fs::write(
        lucis_rover_core::path::os_path(&literal.join("sample.txt")),
        b"selected",
    )
    .unwrap();
    let mut nul = file.into_os_string();
    nul.push("\0ignored");
    for path in [PathBuf::from(nul), literal.join("sample.txt")] {
        let error =
            reveal_with(&path, |_| panic!("Invalid target reached native selection")).unwrap_err();
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::Unsupported
        ));
    }
    assert_eq!(std::fs::read(alias.join("sample.txt")).unwrap(), b"alias");
    assert_eq!(
        std::fs::read(lucis_rover_core::path::os_path(&literal.join("sample.txt"))).unwrap(),
        b"selected"
    );
}

#[test]
fn elevated_parameters_put_the_leading_flag_before_the_folder() {
    let encoded = elevation_parameters(
        Some(std::ffi::OsStr::new("--admin-window")),
        Some(Path::new(r"C:\x y")),
    )
    .unwrap();
    assert_eq!(
        parse_parameters(&encoded),
        vec![
            std::ffi::OsString::from("--admin-window"),
            std::ffi::OsString::from(r"C:\x y")
        ]
    );
}
