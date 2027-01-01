//! Read-only operating-system identity queries.

use std::path::PathBuf;

use windows::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetSystemWindowsDirectoryW, OSVERSIONINFOW,
    },
    Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    },
};

/// Windows' own programs that Lucis Rover starts. They are always run by full path, because
/// Windows resolves a bare program name from the application's folder before System32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemTool {
    Cmd,
    Control,
    Explorer,
    PowerShell,
    Reg,
    Wsl,
}

impl SystemTool {
    /// The program's file name, for messages.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Cmd => "cmd.exe",
            Self::Control => "control.exe",
            Self::Explorer => "explorer.exe",
            Self::PowerShell => "powershell.exe",
            Self::Reg => "reg.exe",
            Self::Wsl => "wsl.exe",
        }
    }
}

/// The full path of a Windows program, from the folders Windows reports (not `PATH` or
/// environment variables).
pub fn system_tool(tool: SystemTool) -> Result<PathBuf, String> {
    Ok(match tool {
        SystemTool::Explorer => windows_directory()?.join(tool.file_name()),
        SystemTool::PowerShell => {
            system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe")
        }
        SystemTool::Cmd | SystemTool::Control | SystemTool::Reg | SystemTool::Wsl => {
            system_directory()?.join(tool.file_name())
        }
    })
}

fn system_directory() -> Result<PathBuf, String> {
    folder(
        |buffer| {
            // SAFETY: the output slice is initialized and stays live for this bounded query;
            // the API retains no pointer after returning.
            unsafe { GetSystemDirectoryW(Some(buffer)) }
        },
        "System32",
    )
}

fn windows_directory() -> Result<PathBuf, String> {
    folder(
        |buffer| {
            // SAFETY: the output slice is initialized and stays live for this bounded query;
            // the API retains no pointer after returning.
            unsafe { GetSystemWindowsDirectoryW(Some(buffer)) }
        },
        "Windows",
    )
}

/// Runs a "copy a folder into this buffer" query: success returns the length written, a
/// buffer that is too small returns the length needed, and failure returns 0.
fn folder(query: impl Fn(&mut [u16]) -> u32, name: &str) -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 260];
    loop {
        let length = query(&mut buffer) as usize;
        if length == 0 {
            return Err(format!(
                "Couldn't find the {name} folder: {}",
                std::io::Error::last_os_error()
            ));
        }
        if length < buffer.len() {
            return Ok(PathBuf::from(crate::wstr::from_wide_os(&buffer[..length])));
        }
        if length > 32_768 {
            return Err(format!("The {name} folder path is too long."));
        }
        buffer.resize(length, 0);
    }
}

/// Whether Windows' "Animation effects" setting is on (true when it can't be read).
pub fn animations_enabled() -> bool {
    let mut on = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the live `on`; no pointer is
    // kept after the call returns.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::from_mut(&mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on.as_bool()
}

pub fn windows_version() -> Result<String, String> {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: RtlGetVersion writes the documented OSVERSIONINFOW structure into
    // this live, correctly sized value; it retains no pointer after returning.
    let status = unsafe { RtlGetVersion(&mut version) };
    if status.0 != 0 {
        return Err(format!(
            "Windows version query failed with NTSTATUS 0x{:08X}.",
            status.0 as u32
        ));
    }
    Ok(format_version(
        version.dwMajorVersion,
        version.dwMinorVersion,
        version.dwBuildNumber,
    ))
}

fn format_version(major: u32, minor: u32, build: u32) -> String {
    format!("{major}.{minor}.{build}")
}

#[cfg(test)]
mod tests {
    use super::{SystemTool, folder, system_tool};

    #[test]
    fn system_tools_resolve_to_full_paths_in_windows_folders() {
        let system32 = system_tool(SystemTool::Reg).unwrap();
        let system32 = system32.parent().unwrap();
        assert!(system32.is_absolute());
        assert!(system32.ends_with("System32") || system32.ends_with("system32"));
        for tool in [
            SystemTool::Control,
            SystemTool::Explorer,
            SystemTool::PowerShell,
            SystemTool::Reg,
            SystemTool::Wsl,
        ] {
            let path = system_tool(tool).unwrap();
            assert!(path.is_absolute(), "{path:?}");
            assert!(
                path.file_name()
                    .unwrap()
                    .eq_ignore_ascii_case(tool.file_name()),
                "{path:?}"
            );
        }
        // Present on every supported Windows installation.
        for tool in [
            SystemTool::Control,
            SystemTool::Explorer,
            SystemTool::PowerShell,
            SystemTool::Reg,
        ] {
            assert!(system_tool(tool).unwrap().is_file(), "{tool:?}");
        }
        assert!(
            system_tool(SystemTool::PowerShell)
                .unwrap()
                .starts_with(system32)
        );
    }

    #[test]
    fn folder_queries_grow_the_buffer_and_report_failures() {
        let long: Vec<u16> = "C:\\"
            .encode_utf16()
            .chain(std::iter::repeat_n(u16::from(b'a'), 400))
            .collect();
        let path = folder(
            |buffer| {
                if buffer.len() <= long.len() {
                    (long.len() + 1) as u32
                } else {
                    buffer[..long.len()].copy_from_slice(&long);
                    long.len() as u32
                }
            },
            "test",
        )
        .unwrap();
        assert_eq!(path.as_os_str().len(), long.len());
        assert!(folder(|_| 0, "test").unwrap_err().contains("test folder"));
        assert!(folder(|_| 40_000, "test").unwrap_err().contains("too long"));
    }

    #[test]
    fn windows_version_text_uses_only_numeric_os_version_fields() {
        assert_eq!(super::format_version(10, 0, 26_100), "10.0.26100");
    }
}
