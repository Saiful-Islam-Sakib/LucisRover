use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) struct Temp(pub(crate) PathBuf);

impl Temp {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-native-fixture-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(lucis_rover_core::path::os_path(&self.0)) {
            let message = format!(
                "Couldn't clean owned native fixture {}: {error}",
                self.0.display()
            );
            if std::thread::panicking() {
                eprintln!("{message}");
            } else {
                panic!("{message}");
            }
        }
    }
}

pub(crate) fn parse_parameters(parameters: &[u16]) -> Vec<std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            UI::Shell::CommandLineToArgvW,
        },
        core::{PCWSTR, PWSTR},
    };

    struct Arguments(*mut PWSTR);
    impl Drop for Arguments {
        fn drop(&mut self) {
            // SAFETY: CommandLineToArgvW returns one local allocation for the array and strings.
            let remaining = unsafe { LocalFree(Some(HLOCAL(self.0.cast()))) };
            if !remaining.0.is_null() {
                let message = format!(
                    "Couldn't free owned Windows argument memory: {}",
                    std::io::Error::last_os_error()
                );
                if std::thread::panicking() {
                    eprintln!("{message}");
                } else {
                    panic!("{message}");
                }
            }
        }
    }

    assert_eq!(parameters.last(), Some(&0));
    let mut line: Vec<u16> = "probe.exe ".encode_utf16().collect();
    line.extend_from_slice(parameters);
    let mut count = 0;
    // SAFETY: The terminated input/count stay live; this call does not launch a process.
    let parsed = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count) };
    assert!(!parsed.is_null(), "{}", std::io::Error::last_os_error());
    let parsed = Arguments(parsed);
    assert!(count >= 1);
    // SAFETY: The native count bounds the array and each terminated string shares its allocation.
    unsafe {
        std::slice::from_raw_parts(parsed.0, count as usize)[1..]
            .iter()
            .map(|value| OsString::from_wide(value.as_wide()))
            .collect()
    }
}

pub(crate) fn shell_item_path(item: &windows::Win32::UI::Shell::IShellItem) -> PathBuf {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::SIGDN_FILESYSPATH};

    // SAFETY: The caller owns the filesystem interface on its initialized thread.
    // GetDisplayName transfers a terminated task allocation, copied before its exact free.
    let units = unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).unwrap();
        let units = name.as_wide().to_vec();
        CoTaskMemFree(Some(name.0.cast()));
        units
    };
    PathBuf::from(OsString::from_wide(&units))
}
