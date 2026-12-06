//! Third-party programs some features rely on: detection, versions, and installing or updating
//! them with winget (rclone selfupdate for the copy we ship, `wsl --update` for WSL).

use std::{
    collections::HashMap,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
    /// What's running now, e.g. "Installing Git…".
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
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
                s.info = info;
                s.detected = true;
                s.busy = None;
                if r.is_ok() {
                    // Anything now at or past the offered version is up to date.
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
            let available = check_updates();
            let n = available.len();
            let mut s = me.state.lock().unwrap();
            s.available = available;
            s.checked_updates = true;
            Ok(match n {
                0 => "All components are up to date.".to_owned(),
                1 => "1 update is available.".to_owned(),
                n => format!("{n} updates are available."),
            })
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

    /// Updates every installed component that has an update (all installed ones if no check
    /// has run). Runs one after another; stops at the first failure.
    pub fn update_all(&self) {
        self.start("Updating components…", |me| {
            let (info, available, checked) = {
                let s = me.state.lock().unwrap();
                (s.info.clone(), s.available.clone(), s.checked_updates)
            };
            let available = if checked { available } else { check_updates() };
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
                "All components are up to date.".to_owned()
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
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [Some(dir), dir.parent().and_then(Path::parent)]
        .into_iter()
        .flatten()
        .map(|d| d.join("tools"))
        .find(|d| d.is_dir())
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
            let version = path.as_ref().and_then(|p| {
                let out = output(Command::new(p).arg("version"), 15).ok()?;
                out.lines()
                    .next()?
                    .strip_prefix("rclone v")
                    .map(str::to_owned)
            });
            Info {
                path,
                version,
                bundled,
            }
        }
        Comp::WinFsp => {
            let path = crate::cloud::winfsp_dll();
            let version = path.as_deref().and_then(file_version);
            Info {
                path,
                version,
                bundled: false,
            }
        }
        Comp::Everything => {
            let path = everything_exe();
            let version = path.as_deref().and_then(file_version);
            Info {
                path,
                version,
                bundled: false,
            }
        }
        Comp::Git => {
            let path = find_on_path("git.exe").or_else(|| {
                Some(PathBuf::from(r"C:\Program Files\Git\cmd\git.exe")).filter(|p| p.is_file())
            });
            let version = path.as_ref().and_then(|p| {
                let out = output(Command::new(p).arg("--version"), 15).ok()?;
                let v = out.trim().strip_prefix("git version ")?;
                Some(v.split(".windows").next().unwrap_or(v).to_owned())
            });
            Info {
                path,
                version,
                bundled: false,
            }
        }
        Comp::Wsl => {
            // The inbox wsl.exe exists even when WSL isn't installed; --version only works on
            // the Store/MSI WSL.
            let out = Command::new("wsl.exe")
                .arg("--version")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let text = crate::wsl::decode_output(&o.stdout);
                    let version = text.lines().next().and_then(|l| {
                        l.rsplit(':')
                            .next()
                            .map(|v| v.trim().to_owned())
                            .filter(|v| v.chars().next().is_some_and(|c| c.is_ascii_digit()))
                    });
                    Info {
                        path: Some(PathBuf::from("wsl.exe")),
                        version,
                        bundled: false,
                    }
                }
                _ => Info::default(),
            }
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
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
        },
        core::{PCWSTR, w},
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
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

fn check_updates() -> HashMap<Comp, String> {
    let mut found = HashMap::new();
    let mut cmd = Command::new("winget");
    cmd.args([
        "upgrade",
        "--include-unknown",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]);
    if let Ok(out) = output(&mut cmd, 300) {
        found.extend(parse_winget_upgrades(&out));
    }
    // The bundled rclone isn't known to winget; ask rclone itself.
    if let Some(p) = bundled("rclone.exe")
        && let Ok(out) = output(Command::new(p).args(["selfupdate", "--check"]), 60)
        && let Some(v) = parse_rclone_check(&out)
    {
        found.insert(Comp::Rclone, v);
    }
    found
}

/// Rows of `winget upgrade` look like `Name  Id  Version  Available  Source`.
fn parse_winget_upgrades(out: &str) -> HashMap<Comp, String> {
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

/// `rclone selfupdate --check` prints `yours:  1.66.0` and `latest: 1.68.1  (released …)`.
fn parse_rclone_check(out: &str) -> Option<String> {
    let field = |name: &str| {
        out.lines()
            .find_map(|l| l.trim().strip_prefix(name))
            .and_then(|r| r.split_whitespace().next())
            .map(|v| v.trim_start_matches('v').to_owned())
    };
    let (yours, latest) = (field("yours:")?, field("latest:")?);
    (yours != latest).then_some(latest)
}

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

/// Runs a command without a console window and returns its stdout, failing on a non-zero exit
/// or after `secs` seconds.
pub(crate) fn output(cmd: &mut Command, secs: u64) -> Result<String, String> {
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start {:?}: {e}", cmd.get_program()))?;
    let read = |r: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|r| Box::new(r) as _));
    let err = read(child.stderr.take().map(|r| Box::new(r) as _));
    let started = Instant::now();
    let status = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break Some(st);
        }
        if started.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    match status {
        Some(st) if st.success() => Ok(out),
        Some(st) => {
            let msg = if err.trim().is_empty() { &out } else { &err };
            let last = msg
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty() && !l.chars().all(|c| "-\\|/ ".contains(c)))
                .unwrap_or("");
            Err(if last.is_empty() {
                format!("It failed (exit code {}).", st.code().unwrap_or(-1))
            } else {
                last.to_owned()
            })
        }
        None => Err("It took too long and was stopped.".into()),
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(parse_rclone_check(newer).as_deref(), Some("1.68.1"));
        let same = "yours:  1.68.1\nlatest: 1.68.1  (released 2024-09-24)\n";
        assert_eq!(parse_rclone_check(same), None);
    }
}
