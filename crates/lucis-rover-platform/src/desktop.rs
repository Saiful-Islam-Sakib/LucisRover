//! Existing Windows environment, discovery and shell-launch adapters.

use std::{
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Storage::FileSystem::GetLongPathNameW,
        System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX, SetErrorMode,
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, ShellExecuteExW,
            },
            WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON1, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
                MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW, SW_SHOWNORMAL,
            },
        },
    },
    core::PCWSTR,
};

use crate::wstr::wide;

mod places;
pub use places::{Discovery, drives, wsl_distros};

/// WinFsp's registered installation directory, retaining the existing optional lookup policy.
pub fn winfsp_dir_from_registry() -> Option<PathBuf> {
    use windows::{
        Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
        core::w,
    };
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: predefined key/static names and the bounded initialized UTF-16 output remain live.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\WOW6432Node\WinFsp"),
            w!("InstallDir"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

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
    show_message(title, message, MB_ICONERROR);
}

pub fn show_warning(title: &str, message: &str) {
    show_message(title, message, MB_ICONWARNING);
}

/// An error with a Yes/No question; true when the user chose Yes (the default button).
pub fn ask_error(title: &str, message: &str) -> bool {
    message_box(
        title,
        message,
        MB_YESNO | MB_DEFBUTTON1 | MB_ICONERROR | MB_SETFOREGROUND,
    ) == IDYES.0
}

fn show_message(title: &str, message: &str, icon: MESSAGEBOX_STYLE) {
    message_box(title, message, MB_OK | icon);
}

fn message_box(title: &str, message: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let title = wide(std::ffi::OsStr::new(title));
    let message = wide(std::ffi::OsStr::new(message));
    // SAFETY: Both terminated strings stay live until the modal native call returns.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
        )
    }
    .0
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
    if shell_execute_with(path, verb, None, native_shell_execute)? {
        Ok(())
    } else {
        Err("The Windows shell command was cancelled.".into())
    }
}

fn native_shell_execute(info: &mut SHELLEXECUTEINFOW) -> windows::core::Result<()> {
    // SAFETY: The caller retains checked strings and its COM apartment through this dispatch.
    // No process handle is requested; NOASYNC completes file dispatch, not the launched program.
    unsafe { ShellExecuteExW(info) }
}

fn shell_execute_with(
    path: &Path,
    verb: &str,
    parameters: Option<&[u16]>,
    dispatch: impl FnOnce(&mut SHELLEXECUTEINFOW) -> windows::core::Result<()>,
) -> Result<bool, String> {
    let file = crate::shell_path::parsing_path(path)
        .map_err(|error| format!("Couldn't prepare the Windows shell target: {error}"))?;
    let verb = crate::wstr::wide_checked(verb)
        .map_err(|error| format!("Couldn't prepare the Windows shell verb: {error}"))?;
    let directory = path
        .parent()
        .map(crate::shell_path::parsing_path)
        .transpose()
        .map_err(|error| format!("Couldn't prepare the Windows shell directory: {error}"))?;
    let _apartment = crate::com::Apartment::sta()
        .map_err(|error| format!("Couldn't initialize the Windows shell: {error}"))?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpFile: PCWSTR(file.as_ptr()),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        lpParameters: parameters.map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match dispatch(&mut info) {
        Ok(()) => Ok(true),
        Err(error) if error.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() => {
            Ok(false)
        }
        Err(error) => Err(crate::error::io_error(error).to_string()),
    }
}

/// The Windows session (console or Remote Desktop) this process runs in.
pub fn session_id() -> std::io::Result<u32> {
    use windows::Win32::System::{
        RemoteDesktop::ProcessIdToSessionId, Threading::GetCurrentProcessId,
    };
    let mut session = 0;
    // SAFETY: GetCurrentProcessId has no preconditions and the output is writable.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }
        .map_err(crate::error::io_error)?;
    Ok(session)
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
pub fn relaunch_elevated(
    exe: &Path,
    leading: Option<&std::ffi::OsStr>,
    folder: Option<&Path>,
) -> Result<bool, String> {
    let params_w = elevation_parameters(leading, folder)
        .map_err(|error| format!("Couldn't prepare administrator arguments: {error}"))?;
    shell_execute_with(exe, "runas", Some(&params_w), native_shell_execute)
        .map_err(|error| format!("Windows couldn't start the app as administrator: {error}"))
}

fn elevation_parameters(
    leading: Option<&std::ffi::OsStr>,
    folder: Option<&Path>,
) -> std::io::Result<Vec<u16>> {
    crate::wstr::command_line(leading.into_iter().chain(folder.map(Path::as_os_str)))
}

/// Opens Explorer with the item selected. Blocking; call from a worker thread.
pub fn reveal_in_explorer(path: &Path) -> std::io::Result<()> {
    reveal_with(path, |item| {
        // SAFETY: This fully qualified identifier stays live on the initialized caller thread.
        // No child array selects the identifier itself in its parent, without command-line parsing.
        unsafe { SHOpenFolderAndSelectItems(item.as_ptr(), None, 0) }
            .map_err(crate::error::io_error)
    })
}

fn reveal_with(
    path: &Path,
    select: impl FnOnce(&crate::shell_path::ItemIdList) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let _apartment = crate::com::Apartment::sta()?;
    let item = crate::shell_path::ItemIdList::parse(path)?;
    select(&item)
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

const CREATE_NEW_CONSOLE: u32 = 0x10;

/// Opens a terminal in `dir`: Windows Terminal if installed, otherwise PowerShell.
/// Folders inside a WSL distro open a Linux shell there instead.
pub fn open_terminal(dir: &Path) -> Result<(), String> {
    let (mut wt, mut fallback) = terminal_commands(dir)?;
    let primary_error = match wt.spawn() {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    fallback
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
        .map_err(|error| {
            format!(
                "Couldn't start a terminal. Windows Terminal: {primary_error}; fallback: {error}"
            )
        })
}

fn terminal_commands(dir: &Path) -> Result<(Command, Command), String> {
    use lucis_rover_core::path::{os_path, wsl_location};
    crate::wstr::wide_checked(dir)
        .map_err(|error| format!("Couldn't prepare the terminal folder: {error}"))?;
    let native = os_path(dir);
    let text = native.to_str().ok_or(
        "Windows Terminal's UTF-8 command interface can't represent this native UTF-16 folder. The folder has not been opened.",
    )?;
    use crate::system_info::{SystemTool, system_tool};
    let shell: Vec<String> = match wsl_location(dir) {
        // Long option names so Windows Terminal doesn't mistake `-d` for its own option.
        // WSL runs by full path, so a `wsl.exe` next to the app is never started.
        Some((distro, linux)) => vec![
            system_tool(SystemTool::Wsl)?
                .into_os_string()
                .into_string()
                .map_err(|_| "Windows' WSL path isn't valid Unicode.".to_owned())?,
            "--distribution".into(),
            distro,
            "--cd".into(),
            linux,
        ],
        None => Vec::new(),
    };
    let mut wt = Command::new("wt.exe");
    // Windows Terminal treats `;` as a command separator unless escaped.
    if shell.is_empty() {
        wt.arg("-d").arg(text.replace(';', r"\;"));
    } else {
        wt.args(shell.iter().map(|a| a.replace(';', r"\;")));
    }
    let fallback = if shell.is_empty() {
        let mut c = Command::new(system_tool(SystemTool::PowerShell)?);
        // Filenames are data, not PowerShell source; curly quotes are also delimiters.
        c.env("LUCIS_ROVER_TERMINAL_DIR", text).args([
            "-NoExit",
            "-Command",
            "Set-Location -LiteralPath $env:LUCIS_ROVER_TERMINAL_DIR",
        ]);
        c
    } else {
        let mut c = Command::new(&shell[0]);
        c.args(&shell[1..]);
        c
    };
    Ok((wt, fallback))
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

#[cfg(test)]
mod tests;
