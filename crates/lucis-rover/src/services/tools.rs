//! Third-party programs some features rely on: detection, versions, and installing or updating
//! them with winget (rclone selfupdate for the copy we ship, `wsl --update` for WSL).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

pub(crate) use crate::platform::process::output;

mod reads;
mod updates;
pub use updates::CheckOutput;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Comp {
    Rclone,
    WinFsp,
    Everything,
    Git,
    Wsl,
}

impl Comp {
    pub const ALL: [Comp; 5] = [
        Comp::Rclone,
        Comp::WinFsp,
        Comp::Everything,
        Comp::Git,
        Comp::Wsl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Comp::Rclone => "rclone",
            Comp::WinFsp => "WinFsp",
            Comp::Everything => "Everything",
            Comp::Git => "Git",
            Comp::Wsl => "Windows Subsystem for Linux",
        }
    }

    /// What the app uses it for.
    pub fn purpose(self) -> &'static str {
        match self {
            Comp::Rclone => "Cloud connections: Google Drive, OneDrive, Dropbox, S3, SFTP and more",
            Comp::WinFsp => "Shows cloud connections as drive letters (used with rclone)",
            Comp::Everything => "Instant whole-PC file name search, when it's running",
            Comp::Git => "Git status badges and the branch in the status bar",
            Comp::Wsl => "Linux files in the sidebar and mounting Linux (ext4, Btrfs) partitions",
        }
    }

    pub fn winget_id(self) -> Option<&'static str> {
        match self {
            Comp::Rclone => Some("Rclone.Rclone"),
            Comp::WinFsp => Some("WinFsp.WinFsp"),
            Comp::Everything => Some("voidtools.Everything"),
            Comp::Git => Some("Git.Git"),
            Comp::Wsl => None,
        }
    }

    /// Installing asks for administrator rights.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Comp::WinFsp | Comp::Wsl | Comp::Git | Comp::Everything
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// The copy shipped with the app (in its `tools` folder).
    pub bundled: bool,
    pub error: Option<String>,
}

impl Info {
    pub fn installed(&self) -> bool {
        self.path.is_some()
    }
}

#[derive(Default)]
pub struct State {
    pub info: HashMap<Comp, Info>,
    /// Newer versions found by the last check.
    pub available: HashMap<Comp, String>,
    pub detected: bool,
    pub checked_updates: bool,
    pub checked: HashSet<Comp>,
    pub check_output: Vec<CheckOutput>,
    /// What's running now, e.g. "Installing Git…".
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
}

impl State {
    fn apply_check(&mut self, report: updates::UpdateCheck) -> Result<String, String> {
        let message = report.message();
        for comp in &report.checked {
            self.available.remove(comp);
        }
        self.checked_updates = report.errors.is_empty();
        self.available.extend(report.available);
        self.checked = report.checked;
        self.check_output = report.output;
        message
    }

    fn apply_detection(&mut self, info: HashMap<Comp, Info>) {
        for comp in Comp::ALL {
            let before = self.info.get(&comp);
            let after = info.get(&comp);
            if before.map(|i| (&i.path, i.bundled)) != after.map(|i| (&i.path, i.bundled)) {
                self.available.remove(&comp);
                self.checked.remove(&comp);
                self.checked_updates = false;
            }
        }
        self.info = info;
        self.detected = true;
    }
}

#[derive(Clone)]
pub struct Components {
    pub state: Arc<Mutex<State>>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Components {
    pub fn new(repaint: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            state: Default::default(),
            repaint: Arc::new(repaint),
        }
    }

    fn start(
        &self,
        status: &str,
        job: impl FnOnce(&Self) -> Result<String, String> + Send + 'static,
    ) {
        {
            let mut s = self.state.lock().unwrap();
            if s.busy.is_some() {
                return;
            }
            s.busy = Some(status.to_owned());
            s.message = None;
        }
        (self.repaint)();
        let me = self.clone();
        thread::spawn(move || {
            let r = job(&me);
            let info = detect_all();
            {
                let mut s = me.state.lock().unwrap();
                s.apply_detection(info);
                s.busy = None;
                if r.is_ok() {
                    // An exact installed match no longer needs that offer.
                    let info = s.info.clone();
                    s.available
                        .retain(|c, v| info.get(c).and_then(|i| i.version.as_ref()) != Some(v));
                }
                s.message = Some(r);
            }
            (me.repaint)();
        });
    }

    /// Finds what's installed (once, unless `force`).
    pub fn detect(&self, force: bool) {
        if !force && self.state.lock().unwrap().detected {
            return;
        }
        self.start("Looking for components…", |_| Ok(String::new()));
    }

    /// Asks winget (and rclone) which components have newer versions.
    pub fn check_updates(&self) {
        self.start("Checking for component updates…", |me| {
            let info = me.state.lock().unwrap().info.clone();
            let report = updates::check(&info, None);
            let mut s = me.state.lock().unwrap();
            s.apply_check(report)
        });
    }

    pub fn install(&self, c: Comp) {
        let verb = if self
            .state
            .lock()
            .unwrap()
            .info
            .get(&c)
            .is_some_and(Info::installed)
        {
            "Updating"
        } else {
            "Installing"
        };
        let note = if c.needs_admin() {
            " Windows may ask for permission."
        } else {
            ""
        };
        self.start(&format!("{verb} {}…{note}", c.label()), move |me| {
            let info = me
                .state
                .lock()
                .unwrap()
                .info
                .get(&c)
                .cloned()
                .unwrap_or_default();
            install(c, &info)?;
            Ok(format!("{} is ready.", c.label()))
        });
    }

    /// Updates reported installed components, checking first when necessary.
    /// Runs one after another; stops at the first failure.
    pub fn update_all(&self) {
        self.start("Updating components…", |me| {
            let (info, available, checked) = {
                let s = me.state.lock().unwrap();
                (s.info.clone(), s.available.clone(), s.checked_updates)
            };
            let available = if checked {
                available
            } else {
                let report = updates::check(&info, None);
                let mut state = me.state.lock().unwrap();
                state.apply_check(report)?;
                state.available.clone()
            };
            let mut done = Vec::new();
            for c in Comp::ALL {
                let i = info.get(&c).cloned().unwrap_or_default();
                if !i.installed() || !available.contains_key(&c) {
                    continue;
                }
                me.state.lock().unwrap().busy = Some(format!("Updating {}…", c.label()));
                (me.repaint)();
                install(c, &i).map_err(|e| format!("{}: {e}", c.label()))?;
                done.push(c.label());
            }
            Ok(if done.is_empty() {
                "No component updates were reported by this check.".to_owned()
            } else {
                format!("Updated {}.", done.join(", "))
            })
        });
    }
}

// ---- detection -------------------------------------------------------------------------

/// The `tools` folder shipped with the app: next to the exe, or two levels up when the exe
/// runs from a versioned `app\<version>` folder.
pub fn bundled_dir() -> Option<PathBuf> {
    crate::platform::dirs::AppDirs::bundled_tools()
}

pub fn bundled(name: &str) -> Option<PathBuf> {
    bundled_dir().map(|d| d.join(name)).filter(|p| p.is_file())
}

fn detect_all() -> HashMap<Comp, Info> {
    Comp::ALL.iter().map(|&c| (c, detect(c))).collect()
}

fn detect(c: Comp) -> Info {
    match c {
        Comp::Rclone => {
            let path = crate::cloud::find_rclone();
            let bundled = path.is_some() && path == bundled("rclone.exe");
            reads::command_info(path, bundled, &["version"], reads::rclone_version, None)
        }
        Comp::WinFsp => {
            let path = crate::cloud::winfsp_dll();
            let version = path.as_deref().and_then(file_version);
            Info {
                path,
                version,
                bundled: false,
                error: None,
            }
        }
        Comp::Everything => {
            let path = everything_exe();
            let version = path.as_deref().and_then(file_version);
            Info {
                path,
                version,
                bundled: false,
                error: None,
            }
        }
        Comp::Git => {
            let path = find_on_path("git.exe").or_else(|| {
                Some(PathBuf::from(r"C:\Program Files\Git\cmd\git.exe")).filter(|p| p.is_file())
            });
            reads::command_info(path, false, &["--version"], reads::git_version, None)
        }
        Comp::Wsl => {
            // The inbox wsl.exe exists even when WSL isn't installed; --version only works on
            // the Store/MSI WSL.
            reads::wsl_info(None)
        }
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn everything_exe() -> Option<PathBuf> {
    let mut cands = vec![
        PathBuf::from(r"C:\Program Files\Everything\Everything.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Everything\Everything.exe"),
    ];
    if let Some(local) = dirs::data_local_dir() {
        cands.push(local.join(r"Programs\Everything\Everything.exe"));
    }
    cands.into_iter().find(|p| p.is_file())
}

/// "1.2.3.4" from a file's version resource.
pub fn file_version(path: &Path) -> Option<String> {
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
        },
        core::{PCWSTR, w},
    };
    let wide = crate::platform::wstr::wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, buf.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        if !VerQueryValueW(buf.as_ptr().cast(), w!("\\"), &mut ptr, &mut len).as_bool()
            || ptr.is_null()
        {
            return None;
        }
        let info = &*(ptr as *const VS_FIXEDFILEINFO);
        let (ms, ls) = (info.dwFileVersionMS, info.dwFileVersionLS);
        Some(format!("{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16))
    }
}

// ---- updates and installs --------------------------------------------------------------

fn install(c: Comp, info: &Info) -> Result<(), String> {
    match c {
        Comp::Rclone if info.bundled => {
            let p = info.path.as_ref().ok_or("rclone is missing.")?;
            output(Command::new(p).args(["selfupdate", "--stable"]), 600).map(|_| ())
        }
        Comp::Wsl => {
            let args = if info.installed() {
                "--update"
            } else {
                "--install --no-distribution"
            };
            elevated("wsl.exe", args)
        }
        _ => {
            let id = c.winget_id().ok_or("No installer is known.")?;
            let verb = if info.installed() {
                "upgrade"
            } else {
                "install"
            };
            let mut cmd = Command::new("winget");
            cmd.args([verb, "-e", "--id", id, "--silent"])
                .args(["--accept-package-agreements", "--accept-source-agreements"])
                .arg("--disable-interactivity");
            match output(&mut cmd, 900) {
                Ok(_) => Ok(()),
                Err(e) if e.starts_with("Couldn't start") => Err(
                    "winget (App Installer) isn't available. Get it from the Microsoft Store."
                        .into(),
                ),
                Err(e) => Err(e),
            }
        }
    }
}

/// Whether Windows' system-wide `LongPathsEnabled` switch is on. The app's manifest already opts
/// in, so with it on every path length works, including in programs we start.
pub fn long_paths_enabled() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut v: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\FileSystem"),
            w!("LongPathsEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut size),
        )
    };
    ok.is_ok() && v == 1
}

impl Components {
    /// Turns on `LongPathsEnabled` (asks for administrator rights).
    pub fn enable_long_paths(&self) {
        self.start(
            "Allowing long paths… Windows will ask for permission.",
            |_| {
                elevated(
                    "reg.exe",
                    r"add HKLM\SYSTEM\CurrentControlSet\Control\FileSystem /v LongPathsEnabled /t REG_DWORD /d 1 /f",
                )?;
                if long_paths_enabled() {
                    Ok("Long paths are on. Programs started from now on can use them.".to_owned())
                } else {
                    Err("Windows didn't save the setting.".to_owned())
                }
            },
        );
    }
}

/// Runs a program as administrator (UAC prompt) and waits for it.
fn elevated(exe: &str, args: &str) -> Result<(), String> {
    use windows::{
        Win32::{
            Foundation::CloseHandle,
            System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
            UI::{
                Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{PCWSTR, w},
    };
    let exe_w: Vec<u16> = exe.encode_utf16().chain([0]).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(args_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        if e.code().0 as u32 == 0x800704C7 {
            "Cancelled.".to_owned()
        } else {
            format!("Couldn't start {exe}: {}", e.message())
        }
    })?;
    let mut code = 0;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    if code == 0 {
        Ok(())
    } else {
        Err(format!("{exe} finished with error code {code:#x}."))
    }
}

#[cfg(test)]
mod tests {
    use super::updates::{parse_rclone_check, parse_winget_upgrades};
    use super::*;

    #[test]
    fn winget_upgrade_rows() {
        let out = "Name        Id              Version  Available Source\n\
                   ------------------------------------------------------\n\
                   Git         Git.Git         2.44.0   2.47.1    winget\n\
                   Everything 1.4 voidtools.Everything 1.4.1.1024 1.4.1.1026 winget\n\
                   Other       Foo.Bar         1.0      2.0       winget\n";
        let found = parse_winget_upgrades(out);
        assert_eq!(found.get(&Comp::Git).map(String::as_str), Some("2.47.1"));
        assert_eq!(
            found.get(&Comp::Everything).map(String::as_str),
            Some("1.4.1.1026")
        );
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn rclone_selfupdate_check() {
        let newer = "yours:  1.66.0\nlatest: 1.68.1  (released 2024-09-24)\n";
        assert_eq!(
            parse_rclone_check(newer).unwrap().as_deref(),
            Some("1.68.1")
        );
        let same = "yours:  1.68.1\nlatest: 1.68.1  (released 2024-09-24)\n";
        assert_eq!(parse_rclone_check(same).unwrap(), None);
    }

    #[test]
    fn failed_sources_keep_known_offers_without_marking_them_current() {
        let mut state = State {
            available: HashMap::from([(Comp::Git, "2.47.1".to_owned())]),
            checked: HashSet::from([Comp::Git]),
            checked_updates: true,
            ..Default::default()
        };
        let report = updates::UpdateCheck {
            checked: HashSet::from([Comp::Rclone]),
            errors: vec!["WinGet is unavailable".to_owned()],
            ..Default::default()
        };
        assert!(state.apply_check(report).is_err());
        assert_eq!(
            state.available.get(&Comp::Git).map(String::as_str),
            Some("2.47.1")
        );
        assert!(!state.checked.contains(&Comp::Git));
        assert!(!state.checked_updates);
        let report = updates::UpdateCheck {
            checked: HashSet::from([Comp::Git]),
            ..Default::default()
        };
        assert!(state.apply_check(report).is_ok());
        assert!(!state.available.contains_key(&Comp::Git));
    }

    #[test]
    fn detection_target_changes_invalidate_only_related_offers() {
        let before = Info {
            path: Some(PathBuf::from(r"C:\system\rclone.exe")),
            ..Default::default()
        };
        let after = Info {
            path: Some(PathBuf::from(r"C:\bundled\rclone.exe")),
            bundled: true,
            ..Default::default()
        };
        let mut state = State {
            info: HashMap::from([(Comp::Rclone, before)]),
            available: HashMap::from([
                (Comp::Rclone, "1.69.0".to_owned()),
                (Comp::Git, "2.47.1".to_owned()),
            ]),
            checked: HashSet::from([Comp::Rclone, Comp::Git]),
            checked_updates: true,
            ..Default::default()
        };
        state.apply_detection(HashMap::from([(Comp::Rclone, after)]));
        assert!(!state.available.contains_key(&Comp::Rclone));
        assert!(state.available.contains_key(&Comp::Git));
        assert!(!state.checked.contains(&Comp::Rclone));
        assert!(state.checked.contains(&Comp::Git));
        assert!(!state.checked_updates);
    }
}
