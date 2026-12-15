//! Read-only operating-system identity queries.

use windows::{
    Wdk::System::SystemServices::RtlGetVersion, Win32::System::SystemInformation::OSVERSIONINFOW,
};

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
    #[test]
    fn windows_version_text_uses_only_numeric_os_version_fields() {
        assert_eq!(super::format_version(10, 0, 26_100), "10.0.26100");
    }
}
