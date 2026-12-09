//! Existing Windows environment, discovery and shell-launch adapters.

use std::{
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetLongPathNameW,
            GetVolumeInformationW,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx},
            Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX, SetErrorMode},
        },
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, SW_SHOWNORMAL},
        },
    },
    core::PCWSTR,
};

use crate::wstr::wide;

/// Expands 8.3 short names (`SAIFUL~1`) to long names. Returns the input if it can't.
pub fn long_path(path: PathBuf) -> PathBuf {
    let input = wide(path.as_os_str());
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: The input is terminated and the output slice remains live for this call.
        let n = unsafe { GetLongPathNameW(PCWSTR(input.as_ptr()), Some(&mut buf)) } as usize;
        if n == 0 {
            return path;
        }
        if n < buf.len() {
            return PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        }
        buf.resize(n, 0);
    }
}

/// Stops Windows from showing modal "There is no disk in the drive" dialogs when we probe drives.
pub fn suppress_critical_error_dialogs() {
    // SAFETY: These process error-mode flags contain no pointers or borrowed state.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
    }
}

pub fn show_error(title: &str, message: &str) {
    let title = wide(std::ffi::OsStr::new(title));
    let message = wide(std::ffi::OsStr::new(message));
    // SAFETY: Both terminated strings stay live until the modal native call returns.
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Opens a file with its default application. Blocking; call from a worker thread.
pub fn shell_open(path: &Path) -> Result<(), String> {
    shell_verb(path, "open")
}

/// Disk images Windows can attach itself (shell "Mount" verb).
pub fn is_mountable_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["iso", "vhd", "vhdx"].contains(&e.to_ascii_lowercase().as_str()))
}

/// Runs a shell verb ("open", "mount", ...) on a file. Blocking; call from a worker thread.
pub fn shell_verb(path: &Path, verb: &str) -> Result<(), String> {
    let verb_w = wide(std::ffi::OsStr::new(verb));
    let file = wide(path.as_os_str());
    let dir = path.parent().map(|p| wide(p.as_os_str()));
    // SAFETY: All terminated strings remain live through the synchronous dispatch;
    // no parent window or externally owned native buffer is supplied.
    let code = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteW(
            None,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    match code {
        c if c > 32 => Ok(()),
        2 | 3 => Err("The file no longer exists.".into()),
        5 => Err("Access denied.".into()),
        31 => Err("No application is associated with this file type.".into()),
        c => Err(format!("Windows couldn't open the file (code {c}).")),
    }
}

/// Whether this process runs with an elevated (administrator) token. Checked once.
pub fn is_elevated() -> bool {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    static ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: The current process pseudo-handle is borrowed, the token is closed,
    // and the output buffer matches the queried TOKEN_ELEVATION layout.
    *ELEVATED.get_or_init(|| unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut info as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && info.TokenIsElevated != 0
    })
}

/// Starts the supplied executable as administrator, opened to `folder`. Shows the UAC
/// prompt; returns `Ok(false)` if the user declines it. Blocking; call from a worker thread.
pub fn relaunch_elevated(exe: &Path, folder: Option<&Path>) -> Result<bool, String> {
    let exe_w = wide(exe.as_os_str());
    let params = folder
        .map(|f| format!("\"{}\"", f.display().to_string().trim_end_matches('\\')))
        .unwrap_or_default();
    let params_w = wide(std::ffi::OsStr::new(&params));
    // SAFETY: Executable/parameter strings remain live through native dispatch;
    // no borrowed window or output allocation is supplied.
    let code = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteW(
            None,
            windows::core::w!("runas"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    match code {
        c if c > 32 => Ok(true),
        5 => Ok(false),
        c => Err(format!(
            "Windows couldn't start the app as administrator (code {c})."
        )),
    }
}

/// Opens Windows Explorer with the item selected — an escape hatch for features we don't have yet.
pub fn reveal_in_explorer(path: &Path) -> std::io::Result<()> {
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(|_| ())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    Ram,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub letter: char,
    pub label: String,
    pub filesystem: String,
    pub kind: DriveKind,
    /// (free, total) in bytes, when the volume is mounted and readable.
    pub space: Option<(u64, u64)>,
}

impl DriveInfo {
    pub fn title(&self) -> String {
        let name = if !self.label.is_empty() {
            self.label.as_str()
        } else {
            match self.kind {
                DriveKind::Fixed => "Local Disk",
                DriveKind::Removable => "Removable Disk",
                DriveKind::Network => "Network Drive",
                DriveKind::Optical => "DVD Drive",
                DriveKind::Ram => "RAM Disk",
                DriveKind::Unknown => "Drive",
            }
        };
        format!("{name} ({}:)", self.letter)
    }

    /// "C: Windows" style, for the drive-letter-first setting.
    pub fn title_letter_first(&self) -> String {
        let t = self.title();
        let name = t.rsplit_once(" (").map(|(n, _)| n).unwrap_or(&t);
        format!("{}: {name}", self.letter)
    }
}

/// Enumerates drive letters. May be slow for disconnected network drives; call from a worker thread.
pub fn drives() -> Vec<DriveInfo> {
    // SAFETY: GetLogicalDrives takes no pointers and returns a scalar mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let letter = (b'A' + i) as char;
            let root = PathBuf::from(format!("{letter}:\\"));
            let root_w = wide(root.as_os_str());
            // SAFETY: The terminated root remains live through the native call.
            let kind = match unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) } {
                2 => DriveKind::Removable,
                3 => DriveKind::Fixed,
                4 => DriveKind::Network,
                5 => DriveKind::Optical,
                6 => DriveKind::Ram,
                _ => DriveKind::Unknown,
            };
            let mut label = [0u16; 261];
            let mut fs = [0u16; 261];
            // SAFETY: The root and both correctly sized output slices remain live.
            let ok = unsafe {
                GetVolumeInformationW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    Some(&mut fs),
                )
                .is_ok()
            };
            let text = |b: &[u16]| {
                String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
            };
            let (mut free, mut total) = (0u64, 0u64);
            // SAFETY: The root and initialized scalar output locations remain live.
            let space = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut free),
                    Some(&mut total),
                    None,
                )
            }
            .ok()
            .map(|_| (free, total));
            DriveInfo {
                root,
                letter,
                label: if ok { text(&label) } else { String::new() },
                filesystem: if ok { text(&fs) } else { String::new() },
                kind,
                space,
            }
        })
        .collect()
}

/// Installed WSL distributions as `\\wsl.localhost\<name>` paths.
///
/// `\\wsl.localhost` only lists distributions that are running, so like Explorer we read the
/// registered ones from the registry; opening one of the paths starts that distribution.
pub fn wsl_distros() -> Vec<PathBuf> {
    let mut names = registered_wsl_distros();
    if let Ok(iter) = std::fs::read_dir(r"\\wsl.localhost\") {
        names.extend(iter.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into())));
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
        .into_iter()
        .map(|n| PathBuf::from(format!(r"\\wsl.localhost\{n}")))
        .collect()
}

fn registered_wsl_distros() -> Vec<String> {
    use windows::{
        Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
            RegGetValueW, RegOpenKeyExW,
        },
        core::{PWSTR, w},
    };
    let mut key = HKEY::default();
    // SAFETY: `key` is a live out-parameter; it is closed below.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss"),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened.is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0.. {
        let mut sub = [0u16; 256];
        let mut len = sub.len() as u32;
        // SAFETY: `sub` holds `len` characters.
        let r = unsafe {
            RegEnumKeyExW(
                key,
                i,
                Some(PWSTR(sub.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if r.is_err() {
            break;
        }
        let mut name = [0u16; 256];
        let mut size = (name.len() * 2) as u32;
        // SAFETY: `sub` is NUL-terminated by RegEnumKeyExW; `name` holds `size` bytes.
        let ok = unsafe {
            RegGetValueW(
                key,
                PCWSTR(sub.as_ptr()),
                w!("DistributionName"),
                RRF_RT_REG_SZ,
                None,
                Some(name.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if ok.is_ok() {
            let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let s = String::from_utf16_lossy(&name[..n]);
            if !s.is_empty() {
                out.push(s);
            }
        }
    }
    // SAFETY: `key` was opened above.
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

const CREATE_NEW_CONSOLE: u32 = 0x10;

/// Opens a terminal in `dir`: Windows Terminal if installed, otherwise PowerShell.
/// Folders inside a WSL distro open a Linux shell there instead.
pub fn open_terminal(dir: &Path) -> Result<(), String> {
    use lucis_rover_core::path::{display_path, wsl_location};
    let shell: Vec<String> = match wsl_location(dir) {
        // Long option names so Windows Terminal doesn't mistake `-d` for its own option.
        Some((distro, linux)) => vec![
            "wsl.exe".into(),
            "--distribution".into(),
            distro,
            "--cd".into(),
            linux,
        ],
        None => Vec::new(),
    };
    let mut text = display_path(dir);
    // `wt -d "C:\"` would read `\"` as an escaped quote; `C:\.` is the same folder.
    if text.ends_with('\\') {
        text.push('.');
    }
    let mut wt = Command::new("wt.exe");
    // Windows Terminal treats `;` as a command separator unless escaped.
    if shell.is_empty() {
        wt.arg("-d").arg(text.replace(';', r"\;"));
    } else {
        wt.args(shell.iter().map(|a| a.replace(';', r"\;")));
    }
    if wt.spawn().is_ok() {
        return Ok(());
    }
    let mut fallback = if shell.is_empty() {
        let mut c = Command::new("powershell.exe");
        c.arg("-NoExit").arg("-Command").arg(format!(
            "Set-Location -LiteralPath '{}'",
            text.replace('\'', "''")
        ));
        c
    } else {
        let mut c = Command::new(&shell[0]);
        c.args(&shell[1..]);
        c
    };
    fallback
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't start a terminal: {e}"))
}

/// Whether Windows has a registered file type for `ext` (no dot, lowercase), which is what
/// Explorer's "Hide extensions for known file types" checks. Cached per extension.
pub fn is_known_extension(ext: &str) -> bool {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW,
    };
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    if ext.is_empty() {
        return false;
    }
    let cache = CACHE.get_or_init(Default::default);
    if let Some(&known) = cache.lock().ok().and_then(|c| c.get(ext).copied()).as_ref() {
        return known;
    }
    let name: Vec<u16> = format!(".{ext}").encode_utf16().chain([0]).collect();
    let mut key = HKEY::default();
    // SAFETY: `name` is NUL-terminated and `key` is closed below when opened.
    let known = unsafe {
        let ok = RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(name.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
        .is_ok();
        if ok {
            let _ = RegCloseKey(key);
        }
        ok
    };
    if let Ok(mut c) = cache.lock() {
        c.insert(ext.to_owned(), known);
    }
    known
}
